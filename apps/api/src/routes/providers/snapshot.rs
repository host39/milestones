use jiff::Timestamp;
use milestones_core::{
    DomainError, DomainResult, PaginationOptions, ProjectStatus, TaskFilter, TaskStatus,
    ViewLayout, WorkParent, WorkScope,
};
use milestones_middleware::HttpError;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::AppState;

const SAMPLED_TASKS: PaginationOptions = PaginationOptions {
    limit: 10,
    offset: 0,
};

/// Only these fields reach the provider. Notes, icons and links stay out.
pub(super) async fn project_snapshot(
    state: &AppState,
    owner: Uuid,
    project_id: Uuid,
) -> Result<Value, HttpError> {
    let parent = WorkParent::Project(project_id);
    let (project, progress, tasks) = tokio::try_join!(
        state.planning.projects.get(owner, project_id),
        state.planning.work.progress(owner, parent),
        state.planning.work.list(owner, parent, SAMPLED_TASKS),
    )
    .map_err(|error| hide(error, "Project", project_id, "ai.project.snapshot.failed"))?;
    let sample: Vec<_> = tasks
        .items
        .iter()
        .map(|task| json!({"title":task.fields().title,"status":task_status(task.status())}))
        .collect();
    let mut snapshot = json!({
        "title":project.fields().title,
        "status":match project.status() {
            ProjectStatus::Open => "open",
            ProjectStatus::InProgress => "inProgress",
            ProjectStatus::Completed => "completed",
        },
        "progress":{"done":progress.done,"total":progress.total},
        "sampledTasks":sample,
        "totalTopLevelTasks":tasks.total,
    });
    if !project.fields().archived {
        let overdue = overdue(state, owner, parent)
            .await
            .map_err(|error| hide(error, "Project", project_id, "ai.project.snapshot.failed"))?;
        snapshot["risk"] = json!({"overdueOpenTopLevelTasks":overdue});
    }
    Ok(snapshot)
}

/// Count unfinished siblings due before today in UTC.
async fn overdue(state: &AppState, owner: Uuid, parent: WorkParent) -> DomainResult<u64> {
    let filter = TaskFilter::parse_at("is:open due:<@today", Timestamp::now())?;
    let page = PaginationOptions {
        limit: 1,
        offset: 0,
    };
    let found = state
        .planning
        .work
        .filtered(owner, parent, filter, page)
        .await?;
    Ok(found.total)
}

pub(super) async fn goal_snapshot(
    state: &AppState,
    owner: Uuid,
    goal_id: Uuid,
) -> Result<Value, HttpError> {
    let (goal, counts) = tokio::try_join!(
        state.planning.goals.get(owner, goal_id),
        state.planning.projects.assistant_counts(owner, goal_id),
    )
    .map_err(|error| hide(error, "Goal", goal_id, "ai.goal.snapshot.failed"))?;
    Ok(json!({
        "title":goal.title(),
        "projectCounts":{
            "open":counts.open,
            "inProgress":counts.in_progress,
            "completed":counts.completed,
        },
    }))
}

pub(super) async fn task_snapshot(
    state: &AppState,
    owner: Uuid,
    scope: WorkScope,
) -> Result<Value, HttpError> {
    let task = state
        .planning
        .work
        .get(owner, scope.parent, scope.item_id)
        .await
        .map_err(|error| hide(error, "Work item", scope.item_id, "ai.task.snapshot.failed"))?;
    let schedule = task.fields().details.schedule;
    Ok(json!({
        "title":task.fields().title,
        "status":task_status(task.status()),
        "start":schedule.start().map(|date| date.to_string()),
        "end":schedule.end().map(|date| date.to_string()),
    }))
}

pub(super) async fn view_snapshot(
    state: &AppState,
    owner: Uuid,
    project_id: Uuid,
    view_id: Uuid,
) -> Result<Value, HttpError> {
    let view = state
        .planning
        .views
        .get(owner, project_id, view_id)
        .await
        .map_err(|error| hide(error, "View", view_id, "ai.view.snapshot.failed"))?;
    Ok(json!({
        "title":view.title(),
        "layout":match view.layout() {
            ViewLayout::Table => "table",
            ViewLayout::Board => "board",
            ViewLayout::Roadmap => "roadmap",
        },
        "filter":view.filter(),
    }))
}

fn task_status(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Todo => "todo",
        TaskStatus::InProgress => "inProgress",
        TaskStatus::Done => "done",
    }
}

fn hide(error: DomainError, entity: &str, id: Uuid, log: &'static str) -> DomainError {
    match error {
        DomainError::EntityNotFound { .. } | DomainError::Forbidden { .. } => {
            DomainError::not_found(entity, id.to_string())
        }
        error => DomainError::internal(log, error),
    }
}
