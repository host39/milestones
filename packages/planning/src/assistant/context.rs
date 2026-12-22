use axum::http::StatusCode;
use futures_util::future::{try_join, try_join3};
use jiff::Timestamp;
use milestones_contracts::{ProviderContextDto, ProviderContextKind};
use milestones_core::{
    DomainError, DomainResult, PaginationOptions, ProjectStatus, TaskFilter, TaskStatus,
    ViewLayout, WorkParent, WorkScope,
};
use milestones_middleware::HttpError;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::Planning;

const SAMPLED_TASKS: PaginationOptions = PaginationOptions {
    limit: 10,
    offset: 0,
};

/// What a question to the assistant is about.
#[derive(Clone, Copy, Debug)]
pub enum Subject {
    Project(Uuid),
    Goal(Uuid),
    Task(WorkScope),
    View { project: Uuid, view: Uuid },
}

impl Subject {
    fn project(self) -> Option<Uuid> {
        match self {
            Self::Project(id) | Self::View { project: id, .. } => Some(id),
            Self::Task(scope) => Some(scope.parent.project_id()),
            Self::Goal(_) => None,
        }
    }
}

/// The summary for the provider. A project can be excluded from it.
pub async fn context(
    state: &Planning,
    owner: Uuid,
    subject: Subject,
) -> Result<ProviderContextDto, HttpError> {
    let (kind, data) = match subject {
        Subject::Project(project) => (
            ProviderContextKind::Project,
            project_snapshot(state, owner, project).await?,
        ),
        Subject::Goal(goal) => (
            ProviderContextKind::Goal,
            goal_snapshot(state, owner, goal).await?,
        ),
        Subject::Task(scope) => (
            ProviderContextKind::Task,
            task_snapshot(state, owner, scope).await?,
        ),
        Subject::View { project, view } => (
            ProviderContextKind::View,
            view_snapshot(state, owner, project, view).await?,
        ),
    };
    if let Some(project) = subject.project()
        && state.projects.assistant_excluded(owner, project).await?
    {
        return Err(HttpError::Status {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "PROJECT_ASSISTANT_EXCLUDED",
            message: "This project is excluded from Ask AI.",
        });
    }
    Ok(ProviderContextDto { kind, data })
}

/// Only these fields reach the provider. Notes, icons and links stay out.
async fn project_snapshot(
    state: &Planning,
    owner: Uuid,
    project_id: Uuid,
) -> Result<Value, HttpError> {
    let parent = WorkParent::Project(project_id);
    let (project, progress, tasks) = try_join3(
        state.projects.get(owner, project_id),
        state.work.progress(owner, parent),
        state.work.list(owner, parent, SAMPLED_TASKS),
    )
    .await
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
async fn overdue(state: &Planning, owner: Uuid, parent: WorkParent) -> DomainResult<u64> {
    let filter = TaskFilter::parse_at("is:open due:<@today", Timestamp::now())?;
    let page = PaginationOptions {
        limit: 1,
        offset: 0,
    };
    let found = state.work.filtered(owner, parent, filter, page).await?;
    Ok(found.total)
}

async fn goal_snapshot(state: &Planning, owner: Uuid, goal_id: Uuid) -> Result<Value, HttpError> {
    let (goal, counts) = try_join(
        state.goals.get(owner, goal_id),
        state.projects.assistant_counts(owner, goal_id),
    )
    .await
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

async fn task_snapshot(
    state: &Planning,
    owner: Uuid,
    scope: WorkScope,
) -> Result<Value, HttpError> {
    let task = state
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

async fn view_snapshot(
    state: &Planning,
    owner: Uuid,
    project_id: Uuid,
    view_id: Uuid,
) -> Result<Value, HttpError> {
    let view = state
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
