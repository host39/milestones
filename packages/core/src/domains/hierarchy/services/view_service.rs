use std::sync::Arc;

use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    AggregateBy, AggregateField, BoardTasks, ColumnLane, DomainError, DomainResult, Edit,
    IterationProgress, MissingWipLimit, NewView, PaginatedResult, PaginationOptions, ProjectView,
    RoadmapEdit, RoadmapTask, TaskMove, ViewAggregates, ViewChange, ViewFilter, ViewRepository,
    ViewValues, WipLimit, WorkHeader,
};

pub struct ViewService {
    views: Arc<dyn ViewRepository>,
}

impl ViewService {
    pub fn new(views: Arc<dyn ViewRepository>) -> Self {
        Self { views }
    }

    pub async fn field_values(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        tasks: &[Uuid],
    ) -> DomainResult<(i64, ViewValues)> {
        ViewValues::check_size(tasks.len(), 0)?;
        self.views
            .field_values(owner, project, view, filter, tasks)
            .await
    }

    pub async fn tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)> {
        self.views.tasks(owner, project, view, filter, page).await
    }

    pub async fn roadmap_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<RoadmapTask>)> {
        self.views
            .roadmap_tasks(owner, project, view, filter, page)
            .await
    }

    pub async fn board_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, BoardTasks)> {
        self.views
            .board_tasks(owner, project, view, filter, page)
            .await
    }

    pub async fn aggregates(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<(i64, ViewAggregates)> {
        self.views
            .aggregates(owner, project, view, filter, field, group_by)
            .await
    }

    pub async fn iteration_progress(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<IterationProgress>)> {
        self.views
            .iteration_progress(owner, project, view, filter, page)
            .await
    }

    pub async fn set_dates(
        &self,
        project: Uuid,
        edit: Edit,
        dates: RoadmapEdit,
    ) -> DomainResult<i64> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.set_dates(project, edit, dates).await
    }

    pub async fn move_task(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
    ) -> DomainResult<ProjectView> {
        movement.validate()?;
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.move_task(project, edit, movement).await
    }

    pub async fn move_column(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
        lane: ColumnLane,
    ) -> DomainResult<ProjectView> {
        movement.validate()?;
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.move_column(project, edit, movement, lane).await
    }

    pub async fn wip_status(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
    ) -> DomainResult<(i64, Vec<(WipLimit, u64)>)> {
        self.views.wip_status(owner, project, view, filter).await
    }

    pub async fn replace_wip(
        &self,
        project: Uuid,
        edit: Edit,
        mut limits: Vec<WipLimit>,
    ) -> DomainResult<i64> {
        WipLimit::validate(&mut limits)?;
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.replace_wip(project, edit, limits).await
    }

    pub async fn remove_missing_wip(
        &self,
        project: Uuid,
        edit: Edit,
        missing: MissingWipLimit,
    ) -> DomainResult<i64> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.remove_missing_wip(project, edit, missing).await
    }

    pub async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectView>> {
        self.views.list(owner, project, page).await
    }

    pub async fn get(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<ProjectView> {
        self.views
            .get(owner, project, id)
            .await?
            .ok_or_else(|| DomainError::not_found("View", id.to_string()))
    }

    pub async fn create(
        &self,
        edit: Edit,
        id: Option<Uuid>,
        input: NewView,
    ) -> DomainResult<ProjectView> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.create(edit, id, input).await
    }

    pub async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: ViewChange,
    ) -> DomainResult<ProjectView> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.change(project, edit, change).await
    }

    pub async fn duplicate(&self, project: Uuid, edit: Edit) -> DomainResult<ProjectView> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.duplicate(project, edit).await
    }

    pub async fn move_view(&self, edit: Edit, view: Uuid, earlier: bool) -> DomainResult<()> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.views.move_view(edit, view, earlier).await
    }
}
