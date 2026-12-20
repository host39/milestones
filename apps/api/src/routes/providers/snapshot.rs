use milestones_core::{DomainError, WorkScope};
use milestones_middleware::HttpError;
use milestones_tools::{Invocation, ReadError, ReadResult, ReadTool, ReadTools};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::tasks::status_dto;
use crate::routes::views::layout_dto;

pub(super) async fn project_snapshot(
    state: &AppState,
    owner: Uuid,
    project_id: Uuid,
) -> Result<Value, HttpError> {
    let projects = [project_id];
    let tools = ReadTools::new(&state.projects, &state.work);
    let invocation = Invocation::ReadOnly {
        owner,
        projects: &projects,
    };
    let project_args = json!({"projectId": project_id}).to_string();
    let tasks_args = json!({"projectId": project_id, "limit": 10}).to_string();
    let lookup = |error| match error {
        ReadError::NotFound | ReadError::Forbidden => {
            DomainError::not_found("Project", project_id.to_string())
        }
        _ => DomainError::internal("ai.project.snapshot.failed", "Project summary unavailable"),
    };
    let project = tools
        .dispatch(invocation, ReadTool::GetProject.name(), &project_args)
        .await
        .map_err(lookup)?;
    let (progress, tasks) = tokio::try_join!(
        tools.dispatch(invocation, ReadTool::GetProgress.name(), &project_args),
        tools.dispatch(invocation, ReadTool::ListTasks.name(), &tasks_args),
    )
    .map_err(lookup)?;
    let (ReadResult::Project(project), ReadResult::Progress(progress), ReadResult::Tasks(tasks)) =
        (project, progress, tasks)
    else {
        return Err(DomainError::internal(
            "ai.project.snapshot.invalid",
            "Project summary unavailable",
        )
        .into());
    };
    let sample: Vec<_> = tasks
        .items
        .into_iter()
        .map(|task| json!({"title":task.title,"status":task.status}))
        .collect();
    Ok(json!({
        "title":project.title,
        "status":project.status,
        "progress":{"done":progress.done,"total":progress.total},
        "sampledTasks":sample,
        "totalTopLevelTasks":tasks.total,
    }))
}

pub(super) async fn goal_snapshot(
    state: &AppState,
    owner: Uuid,
    goal_id: Uuid,
) -> Result<Value, HttpError> {
    let (goal, counts) = tokio::try_join!(
        state.goals.get(owner, goal_id),
        state.projects.counts(owner, goal_id),
    )?;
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
    let task = state.work.get(owner, scope.parent, scope.item_id).await?;
    let fields = task.fields();
    let schedule = &fields.details.schedule;
    Ok(json!({
        "title":fields.title,
        "status":status_dto(task.status()),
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
    let view = state.views.get(owner, project_id, view_id).await?;
    Ok(json!({
        "title":view.title(),
        "layout":layout_dto(view.layout()),
        "filter":view.filter(),
    }))
}
