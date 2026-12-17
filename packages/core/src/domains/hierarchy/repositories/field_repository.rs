use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    CapturedTasks, DomainResult, Edit, FieldChange, FieldImpact, FieldOption, FieldValue,
    Iteration, IterationBatch, IterationSchedule, NewField, OptionInput, PaginatedResult,
    PaginationOptions, ProjectField,
};

#[async_trait]
pub trait FieldRepository: Send + Sync {
    async fn impact(&self, owner: Uuid, project: Uuid, field: Uuid) -> DomainResult<FieldImpact>;

    async fn convert_text(
        &self,
        project: Uuid,
        edit: Edit,
        tasks: CapturedTasks,
    ) -> DomainResult<ProjectField>;

    async fn iteration_schedule(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Option<IterationSchedule>)>;
    async fn set_iteration_schedule(
        &self,
        project: Uuid,
        edit: Edit,
        schedule: Option<IterationSchedule>,
    ) -> DomainResult<i64>;

    async fn iterations(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<Iteration>)>;
    async fn append_iterations(
        &self,
        project: Uuid,
        edit: Edit,
        batch: IterationBatch,
    ) -> DomainResult<(i64, Vec<Iteration>)>;

    async fn update_iteration(
        &self,
        project: Uuid,
        edit: Edit,
        iteration: Uuid,
        name: Option<&str>,
        duration_days: i32,
    ) -> DomainResult<(i64, Iteration)>;

    async fn options(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Vec<FieldOption>)>;
    async fn replace_options(
        &self,
        project: Uuid,
        edit: Edit,
        input: Vec<OptionInput>,
    ) -> DomainResult<(i64, Vec<FieldOption>)>;

    async fn value(
        &self,
        owner: Uuid,
        project: Uuid,
        task: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Option<FieldValue>)>;

    async fn set_value(
        &self,
        project: Uuid,
        field: Uuid,
        field_revision: i64,
        edit: Edit,
        value: Option<&FieldValue>,
    ) -> DomainResult<i64>;

    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectField>>;
    async fn get(&self, owner: Uuid, project: Uuid, id: Uuid)
    -> DomainResult<Option<ProjectField>>;
    async fn create(&self, edit: Edit, input: NewField) -> DomainResult<ProjectField>;
    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: FieldChange,
    ) -> DomainResult<ProjectField>;
}
