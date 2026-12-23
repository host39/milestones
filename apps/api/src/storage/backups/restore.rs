//! Random pending files use the existing orphan queue. Only after the
//! transaction reserves every identity can their real names become visible.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::ErrorKind;
use std::net::IpAddr;
use std::sync::Arc;

use milestones_backup::PreviewError;
use milestones_core::DomainResult;
use milestones_database::repositories::{PgBackupRepository, PreparedMerge};
use uuid::Uuid;

use crate::LocalAttachments;
use crate::storage::backups::Exporter;
use crate::storage::{blocking, directory};

pub(crate) struct Restore {
    storage: Arc<LocalAttachments>,
    owner: Uuid,
    limit: u64,
    files: BTreeMap<Uuid, Uuid>,
    registered: bool,
}

impl Exporter {
    pub(crate) fn restore(&self, owner: Uuid, limit: u64) -> Restore {
        Restore {
            storage: self.storage.clone(),
            owner,
            limit,
            files: BTreeMap::new(),
            registered: false,
        }
    }
}

impl Restore {
    // Called on the validation worker. Never derive a storage name from the
    // archive's filename or expose an unverified stream under a record ID.
    pub(crate) fn stage(&mut self, id: Uuid, size: u64) -> Result<Option<File>, PreviewError> {
        if size > self.limit {
            return Err(PreviewError::Limit);
        }
        let temporary = Uuid::now_v7();
        if !self
            .storage
            .active
            .lock()
            .expect("upload registry")
            .insert(temporary)
        {
            return Err(PreviewError::Storage);
        }
        let name = format!("{}.{temporary}.pending", self.owner);
        match directory::create(&self.storage.directory, &name) {
            Ok(file) => {
                self.files.insert(id, temporary);
                Ok(Some(file))
            }
            Err(_) => {
                self.storage
                    .active
                    .lock()
                    .expect("upload registry")
                    .remove(&temporary);
                Err(PreviewError::Storage)
            }
        }
    }

    fn register(&mut self) -> bool {
        let mut active = self.storage.active.lock().expect("upload registry");
        if self.files.keys().any(|id| active.contains(id)) {
            return false;
        }
        active.extend(self.files.keys().copied());
        self.registered = true;
        true
    }

    pub(crate) async fn apply(
        mut self,
        repository: &PgBackupRepository,
        plan: &PreparedMerge,
        peer: Option<IpAddr>,
        owner_max_bytes: Option<u64>,
    ) -> DomainResult<bool> {
        if self.files.is_empty() {
            return repository.merge(plan, peer).await;
        }
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(id, staging)| (plan.file_id(id), staging))
            .collect();
        // Drain any previous observation of the same names, then exclude
        // these IDs from future sweeps. Reads and normal uploads never wait.
        {
            let _gate = self.storage.reconciliation.clone().lock_owned().await;
            if !self.register() {
                return Ok(false);
            }
        }
        let Some(tx) = repository
            .reserve_merge(plan, peer, owner_max_bytes)
            .await?
        else {
            return Ok(false);
        };
        let handoff = blocking(move || {
            // The worker owns both the active registrations and transaction
            // even if the request is cancelled during linkat or fsync.
            let dir = &self.storage.directory;
            for (id, temporary) in &self.files {
                let source = format!("{}.{temporary}.pending", self.owner);
                let name = format!("{}.{id}", self.owner);
                if let Err(error) = directory::link_pending(dir, &source, &name) {
                    if error.kind() == ErrorKind::AlreadyExists {
                        return Ok(None);
                    }
                    return Err(error);
                }
            }
            dir.sync_all()?;
            Ok(Some((self, tx)))
        })
        .await?;
        let Some((restore, tx)) = handoff else {
            return Ok(false);
        };
        // Never discard a target pending link on COMMIT error or cancellation.
        // Reconciliation waits for its advisory lock and checks committed state.
        tx.commit().await?;
        if blocking(move || {
            for id in restore.files.keys() {
                let name = format!("{}.{id}", restore.owner);
                if directory::publish(&restore.storage.directory, &name).is_err() {
                    tracing::warn!("api.backups.restore.promotion.deferred");
                }
            }
            Ok(())
        })
        .await
        .is_err()
        {
            tracing::warn!("api.backups.restore.promotion.deferred");
        }
        Ok(true)
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if self.files.is_empty() {
            return;
        }
        if self.registered {
            let mut active = self.storage.active.lock().expect("upload registry");
            for id in self.files.keys() {
                active.remove(id);
            }
        }
        // Only the fresh staging links belong to this cleanup. If interrupted,
        // their pending names remain discoverable at the next startup.
        let storage = self.storage.clone();
        let owner = self.owner;
        let files = std::mem::take(&mut self.files);
        tokio::task::spawn_blocking(move || {
            for temporary in files.into_values() {
                let name = format!("{owner}.{temporary}.pending");
                if directory::remove(&storage.directory, &name).is_err() {
                    tracing::warn!("api.backups.restore.cleanup.deferred");
                }
                storage
                    .active
                    .lock()
                    .expect("upload registry")
                    .remove(&temporary);
            }
        });
    }
}
