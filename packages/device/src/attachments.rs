//! Names and sizes of files. The files themselves are encrypted and stored on their own.

use async_trait::async_trait;
use milestones_core::{
    Attachment, AttachmentRepository, AttachmentScope, AttachmentTarget, DomainError, DomainResult,
    Edit, PaginatedResult, PaginationOptions, stale, validate_create, validate_save,
};
use uuid::Uuid;

use crate::rows::AttachmentRow;
use crate::store::{Data, Store, is_live, page, require_current};

impl Data {
    pub fn retained_goal_attachment(&self, owner: Uuid, item: &Attachment) -> bool {
        let AttachmentTarget::Goal(id) = item.target() else {
            return false;
        };
        is_live(item.record(), owner)
            && self.goals.get(id).is_some_and(|goal| {
                goal.id() == id && goal.record().owner() == owner && goal.record().is_deleted()
            })
    }

    fn readable_retained_goal_attachment(
        &self,
        owner: Uuid,
        id: Uuid,
        row: &AttachmentRow,
    ) -> bool {
        row.item.id() == id && row.key.is_some() && self.retained_goal_attachment(owner, &row.item)
    }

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
            let key = data.files.remove(&item.file_id());
            data.attachments.set(
                item.id(),
                AttachmentRow {
                    item: item.clone(),
                    key,
                },
            );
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
                .map(|row| &row.item)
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
                .map(|row| &row.item)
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
            if row.item.file_id() != item.file_id() {
                return Err(stale());
            }
            row.item = item.clone();
            Ok(())
        })
    }
}

impl Store {
    /// Files that arrived after a different device deleted their goal.
    pub fn has_retained_goal_attachments(&self, owner: Uuid) -> bool {
        self.read(|data| {
            data.attachments
                .values()
                .any(|row| data.retained_goal_attachment(owner, &row.item))
        })
    }

    /// Locally readable attachments whose goal has a recorded deletion.
    pub fn retained_goal_attachments(&self, owner: Uuid) -> Vec<Attachment> {
        self.read(|data| {
            data.attachments
                .iter()
                .filter(|(id, row)| data.readable_retained_goal_attachment(owner, *id, row))
                .map(|(_, row)| row.item.clone())
                .collect()
        })
    }

    /// Rechecks a single attachment in the current local records.
    pub fn retained_goal_attachment(&self, owner: Uuid, id: Uuid) -> Option<Attachment> {
        self.read(|data| {
            let row = data.attachments.get(id)?;
            data.readable_retained_goal_attachment(owner, id, row)
                .then(|| row.item.clone())
        })
    }

    /// Retires a live attachment of the owner's deleted goal in the current write.
    pub fn remove_retained_goal_attachment(&self, edit: Edit) -> DomainResult<()> {
        self.write(|data| {
            let current = data
                .attachments
                .get(edit.id)
                .filter(|row| data.readable_retained_goal_attachment(edit.owner, edit.id, row))
                .filter(|_| edit.actor == edit.owner)
                .ok_or_else(|| DomainError::not_found("Attachment", edit.id.to_string()))?;
            let edit = edit.following(current.record());
            let mut item = current.item.clone();
            item.delete(edit)?;
            validate_save(edit, item.record(), "attachment")?;
            require_current(current.record(), edit, item.record())?;
            let row = data.attachments.edit(edit.id).ok_or_else(stale)?;
            row.item = item;
            Ok(())
        })
    }

    /// Identify a lost attachment after an installation restore, without logging its name.
    pub fn attachment_name(&self, id: Uuid) -> Option<String> {
        self.read(|data| {
            let row = data.attachments.get(id)?;
            (!row.record().is_deleted()).then(|| row.item.file_name().to_owned())
        })
    }

    /// Call it before the attachment of an encrypted file is created.
    pub fn add_file_key(&self, file: Uuid, key: String) {
        self.lock().files.insert(file, key);
    }

    /// The key of the file of a live attachment.
    pub fn file_key(&self, file: Uuid) -> Option<String> {
        self.read(|data| {
            data.attachments
                .values()
                .find(|row| row.item.file_id() == file && !row.record().is_deleted())?
                .key
                .clone()
        })
    }
}
