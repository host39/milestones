use std::sync::Arc;

use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    DomainError, DomainResult, Edit, PaginatedResult, PaginationOptions, Progress, Record,
    TaskStatus, WorkFields, WorkHeader, WorkParent, WorkRepository,
};

pub struct WorkService {
    work: Arc<dyn WorkRepository>,
}

impl WorkService {
    pub fn new(work: Arc<dyn WorkRepository>) -> Self {
        Self { work }
    }

    pub async fn create(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        client_id: Option<Uuid>,
        fields: WorkFields,
    ) -> DomainResult<WorkHeader> {
        let edit = normalized(parent_edit)?;
        let record = Record::new(edit.owner, client_id, edit.at)?;
        let item = WorkHeader::new(record, fields)?;
        self.work.create(parent, edit, &item).await?;
        Ok(item)
    }

    pub async fn get(&self, owner: Uuid, parent: WorkParent, id: Uuid) -> DomainResult<WorkHeader> {
        self.work
            .get(owner, parent, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Work item", id.to_string()))
    }

    pub async fn list(
        &self,
        owner: Uuid,
        parent: WorkParent,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>> {
        self.work.list(owner, parent, page).await
    }

    pub async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress> {
        self.work.progress(owner, parent).await
    }

    pub async fn update(
        &self,
        parent: WorkParent,
        edit: Edit,
        fields: WorkFields,
        status: TaskStatus,
    ) -> DomainResult<WorkHeader> {
        let edit = normalized(edit)?;
        let mut item = self.get(edit.owner, parent, edit.id).await?;
        item.update(edit, fields, status)?;
        if item.record().revision() != edit.expected_revision {
            self.work.save(parent, edit, &item).await?;
        }
        Ok(item)
    }

    pub async fn delete(&self, parent: WorkParent, edit: Edit) -> DomainResult<()> {
        let edit = normalized(edit)?;
        let mut item = self.get(edit.owner, parent, edit.id).await?;
        item.delete(edit)?;
        self.work.save(parent, edit, &item).await
    }
}

fn normalized(edit: Edit) -> DomainResult<Edit> {
    Ok(Edit {
        at: instant(edit.at)?,
        ..edit
    })
}
