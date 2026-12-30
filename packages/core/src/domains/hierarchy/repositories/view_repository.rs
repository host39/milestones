use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    AggregateBy, AggregateField, BoardTasks, ColumnLane, DomainResult, Edit, IterationProgress,
    MissingWipLimit, NewView, PaginatedResult, PaginationOptions, ProjectView, RoadmapEdit,
    RoadmapTask, TaskMove, ViewAggregates, ViewChange, ViewFilter, ViewValues, WipLimit,
    WorkHeader,
};

#[async_trait]
pub trait ViewRepository: Send + Sync {
    async fn field_values(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        tasks: &[Uuid],
    ) -> DomainResult<(i64, ViewValues)>;

    async fn tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)>;

    async fn roadmap_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<RoadmapTask>)>;

    async fn board_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, BoardTasks)>;

    async fn aggregates(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<(i64, ViewAggregates)>;

    async fn iteration_progress(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<IterationProgress>)>;

    async fn set_dates(&self, project: Uuid, edit: Edit, dates: RoadmapEdit) -> DomainResult<i64>;

    async fn move_task(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
    ) -> DomainResult<ProjectView>;

    async fn move_column(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
        lane: ColumnLane,
    ) -> DomainResult<ProjectView>;

    async fn wip_status(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
    ) -> DomainResult<(i64, Vec<(WipLimit, u64)>)>;
    async fn replace_wip(
        &self,
        project: Uuid,
        edit: Edit,
        limits: Vec<WipLimit>,
    ) -> DomainResult<i64>;

    async fn remove_missing_wip(
        &self,
        project: Uuid,
        edit: Edit,
        missing: MissingWipLimit,
    ) -> DomainResult<i64>;

    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectView>>;
    async fn get(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<Option<ProjectView>>;
    async fn create(
        &self,
        edit: Edit,
        id: Option<Uuid>,
        input: NewView,
    ) -> DomainResult<ProjectView>;
    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: ViewChange,
    ) -> DomainResult<ProjectView>;
    async fn duplicate(&self, project: Uuid, edit: Edit) -> DomainResult<ProjectView>;
    async fn move_view(&self, edit: Edit, view: Uuid, earlier: bool) -> DomainResult<()>;
}
