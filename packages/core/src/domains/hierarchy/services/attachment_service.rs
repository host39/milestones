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
        scope: AttachmentScope,
        client_id: Option<Uuid>,
        at: Timestamp,
        fields: AttachmentFields,
    ) -> DomainResult<Attachment> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        let item = Attachment::restore(record, scope.target(), fields)?;
        self.attachments.create(owner, scope, &item).await?;
        Ok(item)
    }

    pub async fn get(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        id: Uuid,
    ) -> DomainResult<Attachment> {
        self.attachments
            .get(owner, scope, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Attachment", id.to_string()))
    }

    pub async fn list(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Attachment>> {
        self.attachments.list(owner, scope, page).await
    }

    pub async fn update(
        &self,
        scope: AttachmentScope,
        edit: Edit,
        fields: AttachmentFields,
    ) -> DomainResult<Attachment> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut item = self.get(edit.owner, scope, edit.id).await?;
        item.update(edit, fields)?;
        if item.record().revision() != edit.expected_revision {
            self.attachments.save(scope, edit, &item).await?;
        }
        Ok(item)
    }

    pub async fn delete(&self, scope: AttachmentScope, edit: Edit) -> DomainResult<()> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut item = self.get(edit.owner, scope, edit.id).await?;
        item.delete(edit)?;
        self.attachments.save(scope, edit, &item).await
    }
}
