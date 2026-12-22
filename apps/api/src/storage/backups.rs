//! Only a committed ready row exposes a file. Each attempt writes a fresh,
//! private inode; a cancelled blocking writer cannot publish its own output.

mod restore;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use milestones_core::{BoxError, DomainResult};
use milestones_database::repositories::{BackupAttempt, PgBackupRepository, Snapshot};
use serde::ser::{Error, Serialize, SerializeSeq, Serializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, oneshot};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::LocalAttachments;
use crate::backup::{MAX_BYTES, attachment_path};
use crate::storage::{blocking, directory};

fn filename(id: Uuid) -> String {
    format!(".backup-{id}.zip")
}

#[derive(Clone)]
pub(crate) struct Exporter {
    pub repository: PgBackupRepository,
    pub uploads: Arc<Semaphore>,
    storage: Arc<LocalAttachments>,
}

impl Exporter {
    pub fn new(storage: Arc<LocalAttachments>, pool: milestones_database::DbPool) -> Self {
        Self {
            repository: PgBackupRepository::new(pool),
            uploads: Arc::new(Semaphore::new(1)),
            storage,
        }
    }

    /// Open both handles and durably unlink before writing any uploaded bytes.
    /// Cancellation then drops the scratch file without a path or cleanup job.
    pub async fn scratch(&self) -> DomainResult<(tokio::fs::File, File)> {
        let dir = self.storage.directory.clone();
        blocking(move || {
            let name = format!(".preview-{}", Uuid::now_v7());
            let writer = directory::create(&dir, &name)?;
            let reader = directory::open(&dir, &name);
            directory::remove(&dir, &name)?;
            dir.sync_all()?;
            Ok((tokio::fs::File::from_std(writer), reader?))
        })
        .await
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
            let result = blocking(move || {
                directory::remove(&dir, &filename(id))?;
                dir.sync_all()
            })
            .await;
            if result.is_err() {
                self.repository.defer_retirement(id).await?;
                tracing::warn!("api.backups.retire.failed");
                continue;
            }
            self.repository.forget(id).await?;
        }
        Ok(())
    }

    async fn build(&self, attempt: &BackupAttempt) -> Result<i64, BoxError> {
        let snapshot = self.repository.snapshot(attempt).await?;
        let projects = attempt
            .project_ids
            .as_ref()
            .map(|ids| ids.iter().map(Uuid::to_string).collect::<Vec<_>>());
        let include_attachments = attempt.include_attachments;
        let mut files = Vec::new();
        let mut remaining = MAX_BYTES;
        // File content is immutable. An open handle survives unlink. A deletion
        // between the snapshot and open fails this attempt and retries afresh.
        for row in &snapshot.data["attachments"] {
            let item: Value = serde_json::from_str(row)?;
            let size = item["size"].as_u64().ok_or("invalid size")?;
            remaining = remaining.checked_sub(size).ok_or("backup.size.exceeded")?;
            let id = Uuid::parse_str(item["id"].as_str().ok_or("invalid id")?)?;
            let file_id = *snapshot.files.get(&id).ok_or("missing attachment key")?;
            let file = self
                .storage
                .read_file(attempt.owner_id, file_id, size)
                .await?;
            files.push(file.into_std().await);
        }
        let dir = self.storage.directory.clone();
        let name = filename(attempt.artifact);
        let (cancel, _receiver) = oneshot::channel::<()>();
        // Open exclusively before dispatch. Even a worker delayed beyond
        // cancellation and cleanup can only write to the original inode.
        let file = directory::create(&dir, &name)?;
        tokio::task::spawn_blocking(move || {
            let size = archive(
                file,
                snapshot,
                projects,
                include_attachments,
                files,
                &cancel,
            )?;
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

// Materialize only one record at a time when pretty-printing the compact snapshot.
struct Rows<'a>(&'a [String]);

impl Serialize for Rows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for row in self.0 {
            let mut item: Value = serde_json::from_str(row).map_err(S::Error::custom)?;
            for key in ["createdAt", "updatedAt", "deletedAt", "occurredAt"] {
                if let Some(time) = item.get_mut(key) {
                    let micros = time
                        .as_i64()
                        .ok_or_else(|| S::Error::custom("invalid timestamp"))?;
                    let timestamp =
                        Timestamp::from_microsecond(micros).map_err(S::Error::custom)?;
                    *time = Value::String(timestamp.to_string());
                }
            }
            seq.serialize_element(&item)?;
        }
        seq.end()
    }
}

struct DigestWriter<W> {
    inner: W,
    hash: Sha256,
    size: u64,
}

impl<W: Write> Write for DigestWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hash.update(&bytes[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn copy_attachment<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    row: &mut String,
    mut file: File,
) -> Result<Value, BoxError> {
    let mut item: Value = serde_json::from_str(row)?;
    let id = Uuid::parse_str(item["id"].as_str().ok_or("invalid id")?)?;
    let path = attachment_path(id, item["mimeType"].as_str().ok_or("invalid media type")?);
    zip.start_file(
        &path,
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )?;
    let mut hash = Sha256::new();
    let mut remaining = item["size"].as_u64().ok_or("invalid size")?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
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
    item["sha256"] = Value::String(hex::encode(hash.finalize()));
    item["path"] = Value::String(path);
    *row = serde_json::to_string(&item)?;
    Ok(json!({
        "id":item["id"], "path":item["path"], "name":item["name"],
        "mimeType":item["mimeType"], "size":item["size"], "sha256":item["sha256"]
    }))
}

fn archive(
    file: File,
    mut snapshot: Snapshot,
    projects: Option<Vec<String>>,
    include_attachments: bool,
    files: Vec<File>,
    cancel: &oneshot::Sender<()>,
) -> Result<i64, BoxError> {
    let mut zip = ZipWriter::new(BufWriter::new(Output { file, cancel }));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut attachments = Vec::new();
    let rows = snapshot
        .data
        .get_mut("attachments")
        .ok_or("missing attachments")?;
    if rows.len() != files.len() || (!include_attachments && !rows.is_empty()) {
        return Err("inconsistent backup attachments".into());
    }
    for (row, file) in rows.iter_mut().zip(files) {
        attachments.push(copy_attachment(&mut zip, row, file)?);
    }
    let mut counts = BTreeMap::new();
    let mut data = BTreeMap::new();
    for (&name, rows) in &snapshot.data {
        counts.insert(name, rows.len());
        data.insert(name, Rows(rows));
    }
    zip.start_file("data.json", options)?;
    let mut writer = DigestWriter {
        inner: &mut zip,
        size: 0,
        hash: Sha256::new(),
    };
    serde_json::to_writer_pretty(&mut writer, &data)?;
    let manifest = json!({
        "format":"milestones-backup", "version":1, "app":env!("CARGO_PKG_VERSION"),
        "createdAt":Timestamp::now().to_string(), "projects":projects, "counts":counts,
        "data":{"path":"data.json","size":writer.size,"sha256":hex::encode(writer.hash.finalize())},
        "includeAttachments":include_attachments, "attachments":attachments,
    });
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

    #[cfg(unix)]
    #[sqlx::test(migrations = false)]
    #[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
    async fn failed_unlinks_do_not_block_later_retirements(
        pool: sqlx::PgPool,
    ) -> Result<(), BoxError> {
        milestones_database::operations::migrate::prepare(&pool, true).await?;
        let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
        let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
        let exporter = Exporter::new(storage, pool.clone());
        sqlx::query(
            "INSERT INTO retired_archives (artifact, retired_at, next_attempt)
             SELECT uuidv7(), '2000-01-01', '2000-01-01' FROM generate_series(1,32)",
        )
        .execute(&pool)
        .await?;
        let blocked = exporter.repository.retired().await?;
        assert_eq!(blocked.len(), 32);
        for id in blocked {
            // unlinkat with no directory flag must fail for these names.
            tokio::fs::create_dir(root.join(filename(id))).await?;
        }
        let later = Uuid::now_v7();
        sqlx::query("INSERT INTO retired_archives (artifact) VALUES ($1)")
            .bind(later)
            .execute(&pool)
            .await?;
        let path = root.join(filename(later));
        tokio::fs::write(&path, b"later").await?;
        exporter.cleanup().await?;
        assert_eq!(exporter.repository.retired().await?, vec![later]);
        exporter.cleanup().await?;
        assert!(!tokio::fs::try_exists(path).await?);
        let deferred: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM retired_archives WHERE retired_at = '2000-01-01'
             AND next_attempt > now() AND retry_seconds = 120",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(deferred, 32);
        drop(exporter);
        tokio::fs::remove_dir_all(root).await?;
        Ok(())
    }

    #[test]
    fn empty_attachment_lists_preserve_the_export_choice() -> Result<(), BoxError> {
        for include in [true, false] {
            let snapshot = Snapshot {
                data: BTreeMap::from([("attachments", Vec::new())]),
                files: BTreeMap::new(),
            };
            let path = std::env::temp_dir().join(filename(Uuid::now_v7()));
            let file = File::create_new(&path)?;
            let (cancel, _receiver) = oneshot::channel();
            archive(file, snapshot, None, include, Vec::new(), &cancel)?;
            let bytes = std::fs::read(&path)?;
            std::fs::remove_file(path)?;
            let mut zip = zip::ZipArchive::new(io::Cursor::new(bytes))?;
            let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
            assert_eq!(manifest["includeAttachments"], include);
            assert_eq!(manifest["attachments"], json!([]));
        }
        Ok(())
    }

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
