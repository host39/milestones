//! Only a committed ready row exposes a file. Each attempt writes a fresh,
//! private inode; a cancelled blocking writer cannot publish its own output.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use milestones_core::{BoxError, DomainResult};
use milestones_database::repositories::{BackupAttempt, PgBackupRepository, Snapshot};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::LocalAttachments;
use crate::storage::{blocking, directory};

const MAX_BYTES: u64 = 1024 * 1024 * 1024;

fn filename(id: Uuid) -> String {
    format!(".backup-{id}.zip")
}

#[derive(Clone)]
pub(crate) struct Exporter {
    pub repository: PgBackupRepository,
    storage: Arc<LocalAttachments>,
}

impl Exporter {
    pub fn new(storage: Arc<LocalAttachments>, pool: milestones_database::DbPool) -> Self {
        Self {
            repository: PgBackupRepository::new(pool),
            storage,
        }
    }

    pub async fn run(&self) -> Result<(), BoxError> {
        self.cleanup().await?;
        let Some(attempt) = self.repository.claim(Uuid::now_v7()).await? else {
            return Ok(());
        };
        let build = tokio::time::timeout(Duration::from_secs(270), self.build(&attempt)).await;
        match build {
            Ok(Ok(size)) if self.repository.publish(&attempt, size).await? => Ok(()),
            Ok(Ok(_)) => Err("backup.stale".into()),
            _ => {
                self.repository.fail(&attempt).await?;
                tracing::warn!("api.backups.attempt.failed");
                Ok(())
            }
        }
    }

    async fn cleanup(&self) -> Result<(), BoxError> {
        for id in self.repository.retired().await? {
            let dir = self.storage.directory.clone();
            blocking(move || {
                directory::remove(&dir, &filename(id))?;
                dir.sync_all()
            })
            .await?;
            self.repository.forget(id).await?;
        }
        Ok(())
    }

    async fn build(&self, attempt: &BackupAttempt) -> Result<i64, BoxError> {
        let snapshot = self.repository.snapshot(attempt.owner_id).await?;
        let mut files = Vec::new();
        let mut remaining = MAX_BYTES;
        // File content is immutable. An open handle survives unlink. A deletion
        // between the snapshot and open fails this attempt and retries afresh.
        for row in &snapshot["attachments"] {
            let item: Value = serde_json::from_str(row)?;
            let size = item["size"].as_u64().ok_or("invalid size")?;
            remaining = remaining.checked_sub(size).ok_or("backup.size.exceeded")?;
            let id = Uuid::parse_str(item["id"].as_str().ok_or("invalid id")?)?;
            let file = self.storage.read_file(attempt.owner_id, id, size).await?;
            files.push(file.into_std().await);
        }
        let dir = self.storage.directory.clone();
        let name = filename(attempt.artifact);
        let (cancel, _receiver) = oneshot::channel::<()>();
        tokio::task::spawn_blocking(move || {
            if cancel.is_closed() {
                return Err("backup.cancelled".into());
            }
            let file = directory::create(&dir, &name)?;
            let size = archive(file, snapshot, files, &cancel)?;
            dir.sync_all()?;
            Ok(size)
        })
        .await?
    }

    pub async fn open(&self, artifact: Uuid, size: i64) -> DomainResult<tokio::fs::File> {
        let dir = self.storage.directory.clone();
        blocking(move || {
            let file = directory::open(&dir, &filename(artifact))?;
            if file.metadata()?.len() != size as u64 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(tokio::fs::File::from_std(file))
        })
        .await
    }
}

// Enforce the limit on the actual ZIP, including metadata and central directory.
// ZIP writers seek backwards to patch headers, so count offsets, not writes.
struct Output<'a> {
    file: File,
    cancel: &'a oneshot::Sender<()>,
}

impl Seek for Output<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.is_closed() {
            return Err(io::Error::other("backup.cancelled"));
        }
        if (bytes.len() as u64) > MAX_BYTES.saturating_sub(self.file.stream_position()?) {
            return Err(io::Error::other("backup.size.exceeded"));
        }
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn archive(
    file: File,
    snapshot: Snapshot,
    files: Vec<File>,
    cancel: &oneshot::Sender<()>,
) -> Result<i64, BoxError> {
    let mut zip = ZipWriter::new(BufWriter::new(Output { file, cancel }));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut files = files.into_iter();
    let mut counts = BTreeMap::new();
    let mut attachments = Vec::new();
    let mut data = BTreeMap::new();
    for (name, rows) in snapshot {
        counts.insert(name, rows.len());
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            if cancel.is_closed() {
                return Err("backup.cancelled".into());
            }
            let mut item: Value = serde_json::from_str(&row)?;
            for key in ["createdAt", "updatedAt", "occurredAt"] {
                if let Some(time) = item.get_mut(key) {
                    let micros = time.as_i64().ok_or("invalid timestamp")?;
                    *time = Value::String(Timestamp::from_microsecond(micros)?.to_string());
                }
            }
            if name == "attachments" {
                let mut file = files.next().ok_or("missing file")?;
                let id = Uuid::parse_str(item["id"].as_str().ok_or("invalid id")?)?;
                let ext = match item["mimeType"].as_str() {
                    Some("image/png") => "png",
                    Some("image/jpeg") => "jpg",
                    Some("application/pdf") => "pdf",
                    _ => "bin",
                };
                let path = format!("attachments/{id}.{ext}");
                zip.start_file(&path, options)?;
                let mut hash = Sha256::new();
                let mut remaining = item["size"].as_u64().ok_or("invalid size")?;
                let mut buffer = [0u8; 64 * 1024];
                loop {
                    if cancel.is_closed() {
                        return Err("backup.cancelled".into());
                    }
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    remaining = remaining.checked_sub(n as u64).ok_or("file grew")?;
                    hash.update(&buffer[..n]);
                    zip.write_all(&buffer[..n])?;
                }
                if remaining != 0 {
                    return Err("file truncated".into());
                }
                item["sha256"] = Value::String(format!("{:x}", hash.finalize()));
                item["path"] = Value::String(path);
                attachments.push(json!({
                    "id":item["id"], "path":item["path"], "name":item["name"],
                    "mimeType":item["mimeType"], "size":item["size"], "sha256":item["sha256"]
                }));
            }
            items.push(item);
        }
        data.insert(name, items);
    }
    let bytes = serde_json::to_vec_pretty(&data)?;
    let manifest = json!({
        "format":"milestones-backup", "version":1, "app":env!("CARGO_PKG_VERSION"),
        "createdAt":Timestamp::now().to_string(), "projects":null, "counts":counts,
        "data":{"path":"data.json","size":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))},
        "attachments":attachments,
    });
    zip.start_file("data.json", options)?;
    zip.write_all(&bytes)?;
    zip.start_file("manifest.json", options)?;
    serde_json::to_writer_pretty(&mut zip, &manifest)?;
    let file = zip
        .finish()?
        .into_inner()
        .map_err(|err| err.into_error())?
        .file;
    file.sync_all()?;
    let size = file.metadata()?.len();
    Ok(i64::try_from(size)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_output_stops_on_overflow_or_cancellation() -> io::Result<()> {
        let path = std::env::temp_dir().join(filename(Uuid::now_v7()));
        let file = File::create_new(&path)?;
        let (cancel, receiver) = oneshot::channel();
        let mut output = Output {
            file,
            cancel: &cancel,
        };
        output.seek(SeekFrom::Start(MAX_BYTES - 1))?;
        assert!(output.write_all(b"ab").is_err());
        output.rewind()?;
        output.write_all(b"a")?;
        drop(receiver);
        assert!(output.write_all(b"b").is_err());
        assert_eq!(output.file.metadata()?.len(), 1);
        drop(output.file);
        std::fs::remove_file(path)
    }
}
