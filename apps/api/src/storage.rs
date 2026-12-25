//! The directory is also a durable retry queue. Only pending names may be
//! reclaimed by absence. Published files require a positive tombstone.

pub(crate) mod backups;
mod uploads;

#[cfg(unix)]
mod directory;
#[cfg(not(unix))]
#[path = "storage/unsupported.rs"]
mod directory;

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentScope, AttachmentService, DomainError, DomainResult,
};
use milestones_database::DbPool;
use milestones_database::repositories::{
    ATTACHMENT_QUOTA_EXCEEDED, AttachmentState, PgAttachmentRepository,
};
use milestones_planning::attachments::Files;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use uuid::{Uuid, Variant, Version};

use crate::admission::Queue;

pub struct LocalAttachments {
    pub(crate) chunks: Queue,
    directory: Arc<std::fs::File>,
    identity: Uuid,
    active: Arc<Mutex<HashSet<Uuid>>>,
    upload_slots: Arc<Mutex<Vec<Uuid>>>,
    pub(crate) uploads: Mutex<HashMap<Uuid, PartialUpload>>,
    // Serializes restore handoff against stale reconciliation decisions only.
    reconciliation: Arc<tokio::sync::Mutex<()>>,
    repository: Arc<PgAttachmentRepository>,
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> DomainResult<T> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| DomainError::internal("api.attachments.worker.failed", error))?
        .map_err(|error| DomainError::internal("api.attachments.storage.failed", error))
}

// The installation marker identifies the database, while this independent
// marker distinguishes two directories initially bound to the same database.
fn root_marker(directory: &std::fs::File) -> io::Result<Uuid> {
    use std::io::{Read, Write};

    const MARKER: &str = ".milestones-root";
    const PENDING: &str = ".milestones-root.pending";
    let mut file = match directory::open(directory, MARKER) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // The exclusive root lock rules out an active writer. No binding
            // can have committed before the final link exists.
            let create = match directory::open(directory, PENDING) {
                Ok(pending) => match pending.metadata()?.len() {
                    0..=15 => {
                        directory::remove(directory, PENDING)?;
                        true
                    }
                    16 => {
                        pending.sync_all()?;
                        false
                    }
                    _ => return Err(ErrorKind::InvalidData.into()),
                },
                Err(error) if error.kind() == ErrorKind::NotFound => true,
                Err(error) => return Err(error),
            };
            if create {
                let mut pending = directory::create(directory, PENDING)?;
                pending.write_all(Uuid::now_v7().as_bytes())?;
                pending.sync_all()?;
            }
            directory::publish(directory, MARKER)?;
            directory::open(directory, MARKER)?
        }
        Err(error) => return Err(error),
    };
    let mut bytes = [0; 16];
    file.read_exact(&mut bytes)?;
    if file.metadata()?.len() != 16 {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Uuid::from_bytes(bytes))
}

#[async_trait]
impl Files for LocalAttachments {
    async fn remove(&self, owner: Uuid, file: Uuid) {
        let directory = self.directory.clone();
        if blocking(move || {
            directory::remove(&directory, &format!("{owner}.{file}.pending"))?;
            directory::remove(&directory, &format!("{owner}.{file}"))
        })
        .await
        .is_err()
        {
            tracing::warn!("api.attachments.remove.failed");
        }
    }
}

impl LocalAttachments {
    pub async fn open(path: &Path, pool: DbPool) -> DomainResult<Self> {
        let repository = Arc::new(PgAttachmentRepository::new(pool));
        let identity = repository.storage_id().await?;
        let storage = Self::bind(path, identity, repository).await?;
        let directory = storage.directory.clone();
        let root = blocking(move || root_marker(&directory)).await?;
        storage.repository.bind_root(identity, root).await?;
        storage.release_abandoned().await?;
        Ok(storage)
    }

    async fn bind(
        path: &Path,
        identity: Uuid,
        repository: Arc<PgAttachmentRepository>,
    ) -> DomainResult<Self> {
        let root = path.to_owned();
        let directory = blocking(move || directory::lock(&root, identity)).await?;
        Ok(Self {
            directory: Arc::new(directory),
            identity,
            active: Arc::default(),
            uploads: Mutex::default(),
            upload_slots: Arc::default(),
            chunks: Queue::uploads(4, "UPLOAD_BUSY"),
            reconciliation: Arc::default(),
            repository,
        })
    }

    pub(crate) fn metadata(&self, owner_max_bytes: Option<u64>) -> AttachmentService {
        let repository = match owner_max_bytes {
            None => self.repository.clone(),
            Some(_) => Arc::new(
                self.repository
                    .as_ref()
                    .clone()
                    .with_owner_max_bytes(owner_max_bytes),
            ),
        };
        AttachmentService::new(repository)
    }

    pub(crate) fn reserve_slot(&self, actor: Uuid) -> Option<UploadSlot> {
        self.uploads
            .lock()
            .expect("chunk registry")
            .retain(|_, s| !s.expired());
        UploadSlot::reserve(&self.upload_slots, actor)
    }

    /// Open both handles and durably unlink before writing any uploaded bytes.
    /// Cancellation then drops the scratch file without a path or cleanup job.
    pub(crate) async fn scratch(&self) -> DomainResult<(File, std::fs::File)> {
        let dir = self.directory.clone();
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

    pub(crate) async fn begin(&self, owner: Uuid) -> DomainResult<(Upload, File)> {
        let id = Uuid::now_v7();
        // Register before creating the directory entry, including across cancellation.
        if !self.active.lock().expect("upload registry").insert(id) {
            return Err(DomainError::internal(
                "api.attachments.id.collision",
                "Duplicate upload ID",
            ));
        }
        let upload = Upload {
            directory: self.directory.clone(),
            active: self.active.clone(),
            pending: None,
            owner,
            id,
        };
        let directory = self.directory.clone();
        let file =
            blocking(move || directory::create(&directory, &format!("{owner}.{id}.pending")))
                .await?;
        Ok((upload, File::from_std(file)))
    }

    pub(crate) async fn read(&self, item: &Attachment) -> DomainResult<File> {
        self.read_file(item.record().owner(), item.file_id(), item.byte_size())
            .await
    }

    pub(crate) async fn read_file(
        &self,
        owner: Uuid,
        file_id: Uuid,
        size: u64,
    ) -> DomainResult<File> {
        let name = format!("{owner}.{file_id}");
        let directory = self.directory.clone();
        blocking(move || {
            // A committed row can briefly precede promotion, including after a lost COMMIT reply.
            let file = match directory::open(&directory, &format!("{name}.pending")) {
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    directory::open(&directory, &name)?
                }
                other => other?,
            };
            if file.metadata()?.len() != size {
                return Err(ErrorKind::InvalidData.into());
            }
            Ok(File::from_std(file))
        })
        .await
    }

    pub async fn reconcile(&self) -> DomainResult<()> {
        self.uploads
            .lock()
            .expect("chunk registry")
            .retain(|_, s| !s.expired());
        let guard = Arc::new(self.reconciliation.clone().lock_owned().await);
        self.release_abandoned().await?;
        self.repository.retire_unused_files().await?;
        let retired = self.repository.retired_files(self.identity).await?;
        if !retired.is_empty() {
            let directory = self.directory.clone();
            let protection = guard.clone();
            let removed = blocking(move || {
                let _guard = protection;
                let mut removed = Vec::new();
                for (owner, file) in retired {
                    if directory::remove(&directory, &format!("{owner}.{file}.pending")).is_ok()
                        && directory::remove(&directory, &format!("{owner}.{file}")).is_ok()
                    {
                        removed.push(file);
                    } else {
                        tracing::warn!("api.attachments.retirement.deferred");
                    }
                }
                directory.sync_all()?;
                Ok(removed)
            })
            .await?;
            self.repository.forget_retired(&removed).await?;
        }
        self.reconcile_files(guard).await
    }

    async fn reconcile_files(
        &self,
        guard: Arc<tokio::sync::OwnedMutexGuard<()>>,
    ) -> DomainResult<()> {
        let directory = self.directory.clone();
        let mut entries = blocking(move || directory::entries(&directory)).await?;
        loop {
            let (remaining, mut batch) = blocking(move || {
                let mut batch = Vec::new();
                for name in entries.by_ref() {
                    if let Some((owner, id, pending)) = key(&name?) {
                        batch.push((owner, id, pending));
                    }
                    if batch.len() == 128 {
                        break;
                    }
                }
                Ok((entries, batch))
            })
            .await?;
            if batch.is_empty() {
                return Ok(());
            }
            entries = remaining;
            {
                let active = self.active.lock().expect("upload registry");
                batch.retain(|(_, id, _)| !active.contains(id));
            }
            if batch.is_empty() {
                continue;
            }
            let ids = batch.iter().map(|(_, id, _)| *id).collect::<Vec<_>>();
            let states = self
                .repository
                .file_states(self.identity, &ids)
                .await?
                .into_iter()
                .collect::<HashMap<_, _>>();
            let directory = self.directory.clone();
            let protection = guard.clone();
            blocking(move || {
                // Cancellation cannot release this gate during a filesystem mutation.
                let _guard = protection;
                for (owner, id, pending) in batch {
                    let name = format!("{owner}.{id}");
                    let result = match (states.get(&id), pending) {
                        (
                            Some(AttachmentState::Live {
                                owner: expected,
                                size,
                            }),
                            true,
                        ) if *expected == owner => {
                            directory::open(&directory, &format!("{name}.pending")).and_then(
                                |file| {
                                    if file.metadata()?.len() != *size {
                                        return Err(ErrorKind::InvalidData.into());
                                    }
                                    directory::publish(&directory, &name)
                                },
                            )
                        }
                        (Some(AttachmentState::Deleted { owner: expected }), _)
                            if *expected == owner =>
                        {
                            let suffix = if pending { ".pending" } else { "" };
                            directory::remove(&directory, &format!("{name}{suffix}"))
                        }
                        (Some(AttachmentState::Missing), true) => {
                            directory::remove(&directory, &format!("{name}.pending"))
                        }
                        _ => continue,
                    };
                    if let Err(error) = result {
                        tracing::warn!(kind = ?error.kind(), "api.attachments.retry.failed");
                    }
                }
                Ok(())
            })
            .await?;
        }
    }
}

fn key(name: &str) -> Option<(Uuid, Uuid, bool)> {
    let pending = name.strip_suffix(".pending");
    let base = pending.unwrap_or(name);
    let (owner, id) = base.split_once('.')?;
    let owner = Uuid::parse_str(owner).ok()?;
    let id = Uuid::parse_str(id).ok()?;
    (id.get_variant() == Variant::RFC4122
        && id.get_version() == Some(Version::SortRand)
        && base == format!("{owner}.{id}"))
    .then_some((owner, id, pending.is_some()))
}

// Keep the reservation while a chunk is being written outside the registry.
// Completion, expiry and cancellation all release it through Drop.
pub(crate) struct UploadSlot {
    slots: Arc<Mutex<Vec<Uuid>>>,
    pub actor: Uuid,
}

impl UploadSlot {
    fn reserve(slots: &Arc<Mutex<Vec<Uuid>>>, actor: Uuid) -> Option<Self> {
        let mut active = slots.lock().expect("upload slots");
        if active.len() >= 16 || active.iter().filter(|id| **id == actor).count() >= 2 {
            return None;
        }
        active.push(actor);
        Some(Self {
            slots: Arc::clone(slots),
            actor,
        })
    }
}

impl Drop for UploadSlot {
    fn drop(&mut self) {
        let mut active = self.slots.lock().expect("upload slots");
        let index = active
            .iter()
            .position(|id| *id == self.actor)
            .expect("reserved slot");
        active.swap_remove(index);
    }
}

pub(crate) struct PartialUpload {
    pub upload: Upload,
    pub file: File,
    pub scope: AttachmentScope,
    pub fields: AttachmentFields,
    pub offset: u64,
    pub updated: std::time::Instant,
}

impl PartialUpload {
    pub fn expired(&self) -> bool {
        self.updated.elapsed() >= std::time::Duration::from_secs(30 * 60)
    }
}

pub(crate) struct Upload {
    pending: Option<uploads::Pending>,
    directory: Arc<std::fs::File>,
    active: Arc<Mutex<HashSet<Uuid>>>,
    pub owner: Uuid,
    pub id: Uuid,
}

impl Upload {
    pub async fn save(
        self,
        file: File,
        metadata: &AttachmentService,
        scope: AttachmentScope,
        fields: AttachmentFields,
        at: Timestamp,
    ) -> DomainResult<Attachment> {
        self.sync(file).await?;
        let created = metadata
            .create(self.owner, scope, Some(self.id), at, fields)
            .await;
        let item = match created {
            Ok(item) => item,
            // Access and quota rejections precede all metadata writes. Other errors can
            // include an uncertain COMMIT and must leave bytes for reconciliation.
            Err(error)
                if matches!(
                    error.code(),
                    ATTACHMENT_QUOTA_EXCEEDED | "UNAUTHORIZED" | "FORBIDDEN"
                ) =>
            {
                self.discard().await;
                return Err(error);
            }
            Err(error) => return Err(error.with_field("fileName")),
        };
        self.publish().await?;
        Ok(item)
    }

    pub async fn sync(&self, mut file: File) -> DomainResult<()> {
        file.flush()
            .await
            .map_err(|error| DomainError::internal("api.attachments.flush.failed", error))?;
        file.sync_all()
            .await
            .map_err(|error| DomainError::internal("api.attachments.sync.failed", error))?;
        let directory = self.directory.clone();
        blocking(move || directory.sync_all()).await
    }

    pub async fn discard(mut self) {
        let directory = self.directory.clone();
        let name = format!("{}.{}.pending", self.owner, self.id);
        if blocking(move || directory::remove(&directory, &name))
            .await
            .is_err()
        {
            tracing::warn!("api.attachments.discard.failed");
        }
        self.release().await;
    }

    pub async fn publish(mut self) -> DomainResult<()> {
        self.pending = None;
        let directory = self.directory.clone();
        let name = format!("{}.{}", self.owner, self.id);
        blocking(move || directory::publish(&directory, &name)).await
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        self.cancel();
        self.active
            .lock()
            .expect("upload registry")
            .remove(&self.id);
    }
}

#[cfg(all(test, unix))]
mod tests;
