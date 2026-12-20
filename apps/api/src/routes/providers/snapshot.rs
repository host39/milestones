use milestones_core::{DomainError, WorkScope};
use milestones_middleware::HttpError;
use milestones_tools::{Invocation, ReadError, ReadResult, ReadTool, ReadTools};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::AppState;

pub(super) async fn project_snapshot(
    state: &AppState,
    owner: Uuid,
    project_id: Uuid,
) -> Result<Value, HttpError> {
    let projects = [project_id];
    let tools = tools(state);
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
    let (progress, tasks, risk) = tokio::try_join!(
        tools.dispatch(invocation, ReadTool::GetProgress.name(), &project_args),
        tools.dispatch(invocation, ReadTool::ListTasks.name(), &tasks_args),
        tools.dispatch(invocation, ReadTool::GetProjectRisk.name(), &project_args),
    )
    .map_err(lookup)?;
    let (
        ReadResult::Project(project),
        ReadResult::Progress(progress),
        ReadResult::Tasks(tasks),
        ReadResult::ProjectRisk(risk),
    ) = (project, progress, tasks, risk)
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
    let mut snapshot = json!({
        "title":project.title,
        "status":project.status,
        "progress":{"done":progress.done,"total":progress.total},
        "sampledTasks":sample,
        "totalTopLevelTasks":tasks.total,
    });
    if let Some(overdue) = risk.overdue_open_top_level_tasks {
        snapshot["risk"] = json!({"overdueOpenTopLevelTasks":overdue});
    }
    Ok(snapshot)
}

pub(super) async fn goal_snapshot(
    state: &AppState,
    owner: Uuid,
    goal_id: Uuid,
) -> Result<Value, HttpError> {
    let goal = tools(state)
        .goal(
            Invocation::ReadGoal {
                owner,
                goal: goal_id,
            },
            goal_id,
        )
        .await
        .map_err(|error| lookup(error, "Goal", goal_id, "ai.goal.snapshot.failed"))?;
    Ok(json!({
        "title":goal.title,
        "projectCounts":{
            "open":goal.project_counts.open,
            "inProgress":goal.project_counts.in_progress,
            "completed":goal.project_counts.completed,
        },
    }))
}

pub(super) async fn task_snapshot(
    state: &AppState,
    owner: Uuid,
    scope: WorkScope,
) -> Result<Value, HttpError> {
    let projects = [scope.parent.project_id()];
    let task = tools(state)
        .task(
            Invocation::ReadOnly {
                owner,
                projects: &projects,
            },
            scope,
        )
        .await
        .map_err(|error| lookup(error, "Work item", scope.item_id, "ai.task.snapshot.failed"))?;
    Ok(json!({
        "title":task.summary.title,
        "status":task.summary.status,
        "start":task.start,
        "end":task.end,
    }))
}

pub(super) async fn view_snapshot(
    state: &AppState,
    owner: Uuid,
    project_id: Uuid,
    view_id: Uuid,
) -> Result<Value, HttpError> {
    let projects = [project_id];
    let view = tools(state)
        .view(
            Invocation::ReadOnly {
                owner,
                projects: &projects,
            },
            project_id,
            view_id,
        )
        .await
        .map_err(|error| lookup(error, "View", view_id, "ai.view.snapshot.failed"))?;
    Ok(json!({
        "title":view.title,
        "layout":view.layout,
        "filter":view.filter,
    }))
}

fn tools(state: &AppState) -> ReadTools<'_> {
    ReadTools::new(&state.projects, &state.work, &state.goals, &state.views)
}

fn lookup(error: ReadError, entity: &str, id: Uuid, log: &'static str) -> DomainError {
    match error {
        ReadError::NotFound | ReadError::Forbidden => {
            DomainError::not_found(entity, id.to_string())
        }
        _ => DomainError::internal(log, "Assistant summary unavailable"),
    }
}
