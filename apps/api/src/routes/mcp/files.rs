use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentService, DomainError, DomainResult, WorkScope,
};
use milestones_database::repositories::FilePurpose;
use milestones_tools::{Files, NewFile};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::LocalAttachments;

pub(crate) struct AttachedFiles {
    pub storage: Arc<LocalAttachments>,
    pub metadata: AttachmentService,
    pub max_bytes: u64,
    pub owner_max_bytes: Option<u64>,
}

#[async_trait]
impl Files for AttachedFiles {
    async fn read(&self, attachment: &Attachment) -> DomainResult<Vec<u8>> {
        let mut file = self.storage.read(attachment).await?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .await
            .map_err(|error| DomainError::internal("api.mcp.file.read.failed", error))?;
        Ok(bytes)
    }

    async fn add(
        &self,
        owner: Uuid,
        scope: WorkScope,
        new: NewFile,
        at: Timestamp,
    ) -> DomainResult<Attachment> {
        let fields = AttachmentFields {
            file_name: new.name,
            media_type: new.media_type,
            byte_size: new.bytes.len() as u64,
        };
        if fields.byte_size > self.max_bytes {
            return Err(DomainError::validation(
                "The file exceeds the size limit of this server.",
            ));
        }
        let (upload, mut file) = self
            .storage
            .start(
                owner,
                owner,
                FilePurpose::Attachment,
                self.owner_max_bytes,
                fields.byte_size,
                fields.byte_size,
            )
            .await?;
        if let Err(error) = file.write_all(&new.bytes).await {
            upload.discard().await;
            return Err(DomainError::internal("api.mcp.file.write.failed", error));
        }
        upload
            .save(file, &self.metadata, scope.into(), fields, at)
            .await
    }
}
