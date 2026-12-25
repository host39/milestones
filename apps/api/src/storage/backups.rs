//! Only a committed ready row exposes a file. Each attempt writes a fresh,
//! private inode; a cancelled blocking writer cannot publish its own output.

mod restore;

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::Duration;

use milestones_backup::{MAX_BYTES, PreviewError, Writer, merge};
use milestones_core::{BoxError, DomainResult};
use milestones_database::repositories::{
    BackupAttempt, BackupFailure, PgBackupRepository, Snapshot,
};
use serde_json::Value;
use tokio::sync::{Semaphore, oneshot};
use uuid::Uuid;

use crate::LocalAttachments;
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
            failed => {
                let reason = match &failed {
                    Ok(Err(error)) => failure_reason(error.as_ref()),
                    _ => None,
                };
                self.repository.fail(&attempt, reason).await?;
                tracing::warn!(
                    reason = reason.map_or("transient", BackupFailure::code),
                    "api.backups.attempt.failed"
                );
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
            remaining = remaining.checked_sub(size).ok_or(BackupFailure::Archive)?;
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
        let owner = attempt.owner_id;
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
            let input = ArchiveFile {
                file: directory::open(&dir, &name)?,
                cancel: &cancel,
            };
            merge::plan(input, owner, |_, _| Ok(None)).map_err(|error| -> BoxError {
                match error {
                    PreviewError::Storage => io::Error::other("backup.restore-read.failed").into(),
                    _ => BackupFailure::Restore.into(),
                }
            })?;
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

fn failure_reason(error: &(dyn std::error::Error + 'static)) -> Option<BackupFailure> {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(reason) = error.downcast_ref::<BackupFailure>() {
            return Some(*reason);
        }
        next = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .map(|inner| inner as &(dyn std::error::Error + 'static))
            .or_else(|| error.source());
    }
    None
}

// Enforce the limit on the actual ZIP, including metadata and central directory.
// ZIP writers seek backwards to patch headers, so count offsets, not writes.
struct ArchiveFile<'a> {
    file: File,
    cancel: &'a oneshot::Sender<()>,
}

impl Seek for ArchiveFile<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

impl Read for ArchiveFile<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_closed() {
            return Err(io::Error::other("backup.cancelled"));
        }
        self.file.read(bytes)
    }
}

impl Write for ArchiveFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.is_closed() {
            return Err(io::Error::other("backup.cancelled"));
        }
        if (bytes.len() as u64) > MAX_BYTES.saturating_sub(self.file.stream_position()?) {
            return Err(io::Error::other(BackupFailure::Archive));
        }
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn archive(
    file: File,
    mut snapshot: Snapshot,
    projects: Option<Vec<String>>,
    include_attachments: bool,
    files: Vec<File>,
    cancel: &oneshot::Sender<()>,
) -> Result<i64, BoxError> {
    let rows = snapshot
        .data
        .remove("attachments")
        .ok_or("missing attachments")?;
    if rows.len() != files.len() {
        return Err("inconsistent backup attachments".into());
    }
    let mut writer = Writer::new(BufWriter::new(ArchiveFile { file, cancel }));
    for (row, file) in rows.iter().zip(files) {
        writer.attach(row, file)?;
    }
    let file = writer
        .finish(snapshot.data, projects, include_attachments)?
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
    fn archive_output_stops_on_overflow_or_cancellation() -> io::Result<()> {
        let path = std::env::temp_dir().join(filename(Uuid::now_v7()));
        let file = File::create_new(&path)?;
        let (cancel, receiver) = oneshot::channel();
        let mut output = ArchiveFile {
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
