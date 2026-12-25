use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::{input_text, instant};
use crate::{
    DomainError, DomainResult, Edit, Label, LabelAssignment, LabelFields, LabelRepository,
    LabelScope, PaginatedResult, PaginationOptions, Record, Role, WorkScope,
};

#[derive(Debug, Default)]
pub struct LabelPatch {
    pub name: Option<String>,
    pub color: Option<[u8; 3]>,
    pub description: Option<String>,
}

pub struct LabelService {
    labels: Arc<dyn LabelRepository>,
}

impl LabelService {
    pub fn new(labels: Arc<dyn LabelRepository>) -> Self {
        Self { labels }
    }

    pub async fn create(
        &self,
        owner: Uuid,
        scope: LabelScope,
        client_id: Option<Uuid>,
        at: Timestamp,
        fields: LabelFields,
    ) -> DomainResult<Label> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        input_text("name", Some(&fields.name))?;
        input_text("description", Some(&fields.description))?;
        let label = Label::restore(record, scope, fields)?;
        self.labels.create(owner, &label).await?;
        Ok(label)
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Label> {
        self.labels
            .get(owner, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Label", id.to_string()))
    }

    /// List exactly one scope. Shared labels belong to the same owner.
    pub async fn list(
        &self,
        owner: Uuid,
        scope: LabelScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>> {
        self.labels.list(owner, scope, page).await
    }

    /// Editors can choose a label. Viewers only need labels already on work in this project.
    pub async fn available(
        &self,
        owner: Uuid,
        project_id: Uuid,
        role: Role,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>> {
        self.labels
            .available(owner, project_id, role == Role::Viewer, page)
            .await
    }

    pub async fn update(&self, edit: Edit, patch: LabelPatch) -> DomainResult<Label> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut label = self.get(edit.owner, edit.id).await?;
        let edit = edit.following(label.record());
        input_text("name", patch.name.as_deref())?;
        input_text("description", patch.description.as_deref())?;
        let fields = LabelFields {
            name: patch.name.unwrap_or_else(|| label.name().to_owned()),
            color: patch.color.unwrap_or_else(|| label.color()),
            description: patch
                .description
                .unwrap_or_else(|| label.description().to_owned()),
        };
        label.update(edit, fields)?;
        if label.record().revision() != edit.expected_revision {
            self.labels.save(edit, &label).await?;
        }
        Ok(label)
    }

    pub async fn delete(&self, edit: Edit) -> DomainResult<()> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut label = self.get(edit.owner, edit.id).await?;
        let edit = edit.following(label.record());
        label.delete(edit)?;
        self.labels.save(edit, &label).await
    }

    pub async fn assign(
        &self,
        owner: Uuid,
        scope: WorkScope,
        label_id: Uuid,
        client_id: Option<Uuid>,
        at: Timestamp,
    ) -> DomainResult<LabelAssignment> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        let assignment = LabelAssignment::new(record, scope, label_id);
        self.labels.assign(owner, &assignment).await?;
        Ok(assignment)
    }

    pub async fn assignments(
        &self,
        owner: Uuid,
        scope: WorkScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LabelAssignment>> {
        self.labels.assignments(owner, scope, page).await
    }

    pub async fn unassign(&self, scope: WorkScope, edit: Edit) -> DomainResult<()> {
        self.labels
            .unassign(
                scope,
                Edit {
                    at: instant(edit.at)?,
                    ..edit
                },
            )
            .await
    }
}
