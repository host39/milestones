//! A pending upload has one caller slot and one durable reservation, across
//! every chunk. Only the transaction publishing the file consumes that row.

use std::sync::Arc;

use milestones_core::{DomainError, DomainResult};
use milestones_database::repositories::{FilePurpose, PgAttachmentRepository};
use tokio::fs::File;
use uuid::Uuid;

use crate::storage::{LocalAttachments, Upload, UploadSlot, blocking, directory};

pub(super) struct Pending {
    slot: UploadSlot,
    repository: Arc<PgAttachmentRepository>,
    purpose: FilePurpose,
    limit: Option<u64>,
    granted: u64,
}

impl LocalAttachments {
    pub(crate) async fn start(
        &self,
        actor: Uuid,
        owner: Uuid,
        purpose: FilePurpose,
        limit: Option<u64>,
        minimum: u64,
        preferred: u64,
    ) -> DomainResult<(Upload, File)> {
        let slot = self.reserve_slot(actor).ok_or_else(|| {
            DomainError::business_rule(
                "Too many uploads in progress. Try again later.",
                "UPLOAD_BUSY",
            )
        })?;
        let (mut upload, file) = self.begin(owner).await?;
        // Install the cancellation guard before dispatching the reservation.
        upload.pending = Some(Pending {
            slot,
            repository: self.repository.clone(),
            purpose,
            limit,
            granted: 0,
        });
        if let Err(error) = upload.reserve(minimum, preferred).await {
            drop(file);
            upload.discard().await;
            return Err(error);
        }
        Ok((upload, file))
    }

    /// The bound directory lock excludes another process. Read rows first so
    /// new uploads cannot be mistaken for orphans when checking the registry.
    pub(super) async fn release_abandoned(&self) -> DomainResult<()> {
        for (owner, id) in self.repository.pending_uploads().await? {
            if !self.active.lock().expect("upload registry").contains(&id) {
                abandon(&self.repository, self.directory.clone(), owner, id).await?;
            }
        }
        Ok(())
    }
}

impl Upload {
    pub(crate) fn actor(&self) -> Uuid {
        self.pending.as_ref().expect("pending upload").slot.actor
    }

    async fn reserve(&mut self, minimum: u64, preferred: u64) -> DomainResult<()> {
        let pending = self.pending.as_mut().expect("pending upload");
        pending.granted = pending
            .repository
            .reserve_upload(
                self.owner,
                self.id,
                pending.purpose,
                pending.limit,
                minimum,
                preferred,
            )
            .await?;
        Ok(())
    }

    /// Cap lookahead at 64 KiB for uploads with no file length. A short
    /// final window can fill the quota exactly, even with multipart framing.
    pub(crate) async fn cover(&mut self, size: u64) -> DomainResult<()> {
        let pending = self.pending.as_ref().expect("pending upload");
        if pending.limit.is_some() && size > pending.granted {
            self.reserve(size, size.next_multiple_of(64 * 1024)).await?;
        }
        Ok(())
    }

    pub(super) async fn release(&mut self) {
        if let Some(pending) = &self.pending
            && pending
                .repository
                .abandon_upload(self.owner, self.id)
                .await
                .is_ok()
        {
            self.pending = None;
        }
    }

    pub(super) fn cancel(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let owner = self.owner;
        let id = self.id;
        let directory = self.directory.clone();
        runtime.spawn(async move {
            let _slot = pending.slot;
            if abandon(&pending.repository, directory, owner, id)
                .await
                .is_err()
            {
                tracing::warn!("api.attachments.cancel.deferred");
            }
        });
    }
}

async fn abandon(
    repository: &PgAttachmentRepository,
    directory: Arc<std::fs::File>,
    owner: Uuid,
    id: Uuid,
) -> DomainResult<()> {
    // When COMMIT succeeded, the row is gone and the pending inode may
    // already be the only copy of a live file. Reconciliation promotes it.
    if repository.abandon_upload(owner, id).await? {
        blocking(move || directory::remove(&directory, &format!("{owner}.{id}.pending"))).await?;
    }
    Ok(())
}
