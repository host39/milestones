use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    DomainResult, Edit, FieldChange, FieldOption, FieldValue, NewField, OptionInput,
    PaginatedResult, PaginationOptions, ProjectField,
};

#[async_trait]
pub trait FieldRepository: Send + Sync {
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
