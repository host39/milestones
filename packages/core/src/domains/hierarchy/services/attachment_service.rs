use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    Attachment, AttachmentFields, AttachmentRepository, AttachmentScope, DomainError, DomainResult,
    Edit, PaginatedResult, PaginationOptions, Record,
};

pub struct AttachmentService {
    attachments: Arc<dyn AttachmentRepository>,
}

impl AttachmentService {
    pub fn new(attachments: Arc<dyn AttachmentRepository>) -> Self {
        Self { attachments }
    }

    pub async fn create(
        &self,
        owner: Uuid,
        scope: impl Into<AttachmentScope>,
        client_id: Option<Uuid>,
        at: Timestamp,
        fields: AttachmentFields,
    ) -> DomainResult<Attachment> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        let scope = scope.into();
        let item = Attachment::restore(record, scope.target(), fields)?;
        self.attachments.create(owner, scope, &item).await?;
        Ok(item)
    }

    pub async fn get(
        &self,
        owner: Uuid,
        scope: impl Into<AttachmentScope>,
        id: Uuid,
    ) -> DomainResult<Attachment> {
        self.attachments
            .get(owner, scope.into(), id)
            .await?
            .ok_or_else(|| DomainError::not_found("Attachment", id.to_string()))
    }

    pub async fn list(
        &self,
        owner: Uuid,
        scope: impl Into<AttachmentScope>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Attachment>> {
        self.attachments.list(owner, scope.into(), page).await
    }

    pub async fn update(
        &self,
        scope: impl Into<AttachmentScope>,
        edit: Edit,
        fields: AttachmentFields,
    ) -> DomainResult<Attachment> {
        self.modify(scope.into(), edit, |_| fields).await
    }

    pub async fn rename(
        &self,
        scope: impl Into<AttachmentScope>,
        edit: Edit,
        file_name: String,
    ) -> DomainResult<Attachment> {
        self.modify(scope.into(), edit, |item| AttachmentFields {
            file_name,
            media_type: item.media_type().to_owned(),
            byte_size: item.byte_size(),
        })
        .await
    }

    async fn modify(
        &self,
        scope: AttachmentScope,
        edit: Edit,
        fields: impl FnOnce(&Attachment) -> AttachmentFields,
    ) -> DomainResult<Attachment> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut item = self.get(edit.owner, scope, edit.id).await?;
        let edit = edit.following(item.record());
        item.update(edit, fields(&item))?;
        if item.record().revision() != edit.expected_revision {
            self.attachments.save(scope, edit, &item).await?;
        }
        Ok(item)
    }

    /// Return the exact file retired by the committed delete for post-commit cleanup.
    pub async fn delete(
        &self,
        scope: impl Into<AttachmentScope>,
        edit: Edit,
    ) -> DomainResult<Uuid> {
        let scope = scope.into();
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut item = self.get(edit.owner, scope, edit.id).await?;
        let edit = edit.following(item.record());
        item.delete(edit)?;
        self.attachments.save(scope, edit, &item).await?;
        Ok(item.file_id())
    }
}
