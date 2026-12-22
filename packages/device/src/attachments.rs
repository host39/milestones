//! Names and sizes of files. The files themselves are encrypted and stored on their own.

use async_trait::async_trait;
use milestones_core::{
    Attachment, AttachmentRepository, AttachmentScope, DomainError, DomainResult, Edit,
    PaginatedResult, PaginationOptions, stale, validate_create, validate_save,
};
use uuid::Uuid;

use crate::store::{Data, Store, is_live, page, require_current};

impl Data {
    fn require_target(&self, owner: Uuid, scope: AttachmentScope) -> DomainResult<()> {
        match scope {
            AttachmentScope::Goal(id) => self
                .live_goal(owner, id)
                .map(|_| ())
                .ok_or_else(|| DomainError::not_found("Goal", id.to_string())),
            AttachmentScope::Work(work) => self
                .live_work(owner, work)
                .map(|_| ())
                .ok_or_else(|| DomainError::not_found("Work item", work.item_id.to_string())),
        }
    }
}

#[async_trait]
impl AttachmentRepository for Store {
    async fn create(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        item: &Attachment,
    ) -> DomainResult<()> {
        validate_create(owner, item.record(), "attachment")?;
        self.write(|data| {
            data.require_target(owner, scope)?;
            data.require_new_id(item.id())?;
            data.attachments.set(item.id(), item.clone());
            Ok(())
        })
    }

    async fn get(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        id: Uuid,
    ) -> DomainResult<Option<Attachment>> {
        Ok(self.read(|data| {
            data.require_target(owner, scope).ok()?;
            data.attachments
                .get(id)
                .filter(|item| is_live(item.record(), owner) && item.target() == scope.target())
                .cloned()
        }))
    }

    async fn list(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Attachment>> {
        self.read(|data| {
            data.require_target(owner, scope)?;
            let items = data
                .attachments
                .values()
                .filter(|item| is_live(item.record(), owner) && item.target() == scope.target())
                .collect();
            Ok(page(items, options, Attachment::clone))
        })
    }

    async fn save(
        &self,
        scope: AttachmentScope,
        edit: Edit,
        item: &Attachment,
    ) -> DomainResult<()> {
        validate_save(edit, item.record(), "attachment")?;
        self.write(|data| {
            data.require_target(edit.owner, scope)?;
            let row = data.attachments.edit(edit.id).ok_or_else(stale)?;
            require_current(row.record(), edit, item.record())?;
            *row = item.clone();
            Ok(())
        })
    }
}
