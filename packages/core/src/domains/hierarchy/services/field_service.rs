use std::sync::Arc;

use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    CapturedTasks, DomainError, DomainResult, Edit, FieldChange, FieldImpact, FieldOption,
    FieldRepository, FieldValue, Iteration, IterationBatch, IterationSchedule, NewField,
    OptionInput, PaginatedResult, PaginationOptions, ProjectField,
};

pub struct FieldService {
    fields: Arc<dyn FieldRepository>,
}

impl FieldService {
    pub fn new(fields: Arc<dyn FieldRepository>) -> Self {
        Self { fields }
    }

    pub async fn impact(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<FieldImpact> {
        self.fields.impact(owner, project, field).await
    }

    pub async fn convert_text(
        &self,
        project: Uuid,
        edit: Edit,
        tasks: Vec<(Uuid, i64)>,
    ) -> DomainResult<ProjectField> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields
            .convert_text(project, edit, CapturedTasks::new(tasks)?)
            .await
    }

    pub async fn iteration_schedule(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Option<IterationSchedule>)> {
        self.fields.iteration_schedule(owner, project, field).await
    }

    pub async fn set_iteration_schedule(
        &self,
        project: Uuid,
        edit: Edit,
        schedule: Option<IterationSchedule>,
    ) -> DomainResult<i64> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields
            .set_iteration_schedule(project, edit, schedule)
            .await
    }

    pub async fn iterations(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<Iteration>)> {
        self.fields.iterations(owner, project, field, page).await
    }

    pub async fn append_iterations(
        &self,
        project: Uuid,
        edit: Edit,
        batch: IterationBatch,
    ) -> DomainResult<(i64, Vec<Iteration>)> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields.append_iterations(project, edit, batch).await
    }

    pub async fn update_iteration(
        &self,
        project: Uuid,
        edit: Edit,
        iteration: Uuid,
        name: Option<&str>,
        duration_days: i32,
    ) -> DomainResult<(i64, Iteration)> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields
            .update_iteration(project, edit, iteration, name, duration_days)
            .await
    }

    pub async fn options(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Vec<FieldOption>)> {
        self.fields.options(owner, project, field).await
    }

    pub async fn replace_options(
        &self,
        project: Uuid,
        edit: Edit,
        input: Vec<OptionInput>,
    ) -> DomainResult<(i64, Vec<FieldOption>)> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields.replace_options(project, edit, input).await
    }

    pub async fn value(
        &self,
        owner: Uuid,
        project: Uuid,
        task: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Option<FieldValue>)> {
        self.fields.value(owner, project, task, field).await
    }

    pub async fn set_value(
        &self,
        project: Uuid,
        field: Uuid,
        field_revision: i64,
        edit: Edit,
        value: Option<&FieldValue>,
    ) -> DomainResult<i64> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields
            .set_value(project, field, field_revision, edit, value)
            .await
    }

    pub async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectField>> {
        self.fields.list(owner, project, page).await
    }

    pub async fn get(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<ProjectField> {
        self.fields
            .get(owner, project, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Field", id.to_string()))
    }

    pub async fn create(&self, edit: Edit, input: NewField) -> DomainResult<ProjectField> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields.create(edit, input).await
    }

    pub async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: FieldChange,
    ) -> DomainResult<ProjectField> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.fields.change(project, edit, change).await
    }
}
