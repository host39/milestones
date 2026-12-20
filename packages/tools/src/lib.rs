//! Internal, read-only planning tools shared by trusted adapters.

use jiff::Timestamp;
use milestones_core::{
    DEFAULT_PAGE_SIZE, DomainError, GoalService, PaginationOptions, ProjectService, TaskFilter,
    ViewService, WorkParent, WorkScope, WorkService,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

mod result;

pub use crate::result::{
    GoalSummary, ProgressSummary, ProjectCountSummary, ProjectRiskSummary, ProjectState,
    ProjectSummary, ReadResult, SavedViewLayout, TaskDetails, TaskPage, TaskState, TaskSummary,
    ViewSummary,
};

const MAX_ARGUMENT_BYTES: usize = 1024;
const MAX_PAGE_SIZE: u32 = 50;
const MAX_OFFSET: u32 = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadTool {
    GetProject,
    GetTask,
    ListTasks,
    GetProgress,
    GetGoal,
    GetView,
    GetProjectRisk,
}

impl ReadTool {
    pub const ALL: [Self; 7] = [
        Self::GetProject,
        Self::GetTask,
        Self::ListTasks,
        Self::GetProgress,
        Self::GetGoal,
        Self::GetView,
        Self::GetProjectRisk,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::GetProject => "get_project",
            Self::GetTask => "get_task",
            Self::ListTasks => "list_tasks",
            Self::GetProgress => "get_progress",
            Self::GetGoal => "get_goal",
            Self::GetView => "get_view",
            Self::GetProjectRisk => "get_project_risk",
        }
    }

    /// Metadata for adapters that describe the same input handled by `dispatch`.
    pub fn definition(self) -> Value {
        let uuid = || json!({"type":"string", "format":"uuid"});
        let nullable_uuid = || json!({"type":["string", "null"], "format":"uuid"});
        let (description, properties, required) = match self {
            Self::GetProject => (
                "Read one project's title and status.",
                json!({"projectId":uuid()}),
                vec!["projectId"],
            ),
            Self::GetTask => (
                "Read a task or one-level subtask inside a selected project.",
                json!({"projectId":uuid(), "taskId":uuid(), "parentTaskId":nullable_uuid()}),
                vec!["projectId", "taskId"],
            ),
            Self::ListTasks => (
                "List top-level tasks or the subtasks of a selected task.",
                json!({
                    "projectId":uuid(), "parentTaskId":nullable_uuid(),
                    "limit":{"type":"integer", "minimum":1, "maximum":MAX_PAGE_SIZE, "default":DEFAULT_PAGE_SIZE},
                    "offset":{"type":"integer", "minimum":0, "maximum":MAX_OFFSET, "default":0}
                }),
                vec!["projectId"],
            ),
            Self::GetProgress => (
                "Count finished and total tasks in a selected project.",
                json!({"projectId":uuid()}),
                vec!["projectId"],
            ),
            Self::GetGoal => (
                "Read a goal and its eligible project counts.",
                json!({"goalId":uuid()}),
                vec!["goalId"],
            ),
            Self::GetView => (
                "Read metadata for one saved view inside a selected project.",
                json!({"projectId":uuid(), "viewId":uuid()}),
                vec!["projectId", "viewId"],
            ),
            Self::GetProjectRisk => (
                "Count unfinished top-level tasks due before today in a selected project.",
                json!({"projectId":uuid()}),
                vec!["projectId"],
            ),
        };
        json!({
            "name":self.name(), "description":description,
            "inputSchema":{"type":"object", "properties":properties, "required":required, "additionalProperties":false},
            "annotations":{"readOnlyHint":true}
        })
    }
}

/// Effective access for this invocation, supplied by the trusted calling adapter.
#[derive(Clone, Copy)]
pub enum Invocation<'a> {
    Disabled,
    ReadOnly {
        owner: Uuid,
        projects: &'a [Uuid],
    },
    /// A separate grant for one goal and its eligible aggregate project counts.
    ReadGoal {
        owner: Uuid,
        goal: Uuid,
    },
}

impl Invocation<'_> {
    fn project_owner(self, project: Uuid) -> Result<Uuid, ReadError> {
        match self {
            Self::ReadOnly { owner, projects } if projects.contains(&project) => Ok(owner),
            Self::Disabled => Err(ReadError::Disabled),
            _ => Err(ReadError::Forbidden),
        }
    }

    fn goal_owner(self, id: Uuid) -> Result<Uuid, ReadError> {
        match self {
            Self::ReadGoal { owner, goal } if goal == id => Ok(owner),
            Self::Disabled => Err(ReadError::Disabled),
            _ => Err(ReadError::Forbidden),
        }
    }
}

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReadError {
    #[error("Planning tools are disabled.")]
    Disabled,
    #[error("Unknown planning tool.")]
    UnknownTool,
    #[error("Invalid planning tool arguments.")]
    InvalidArguments,
    #[error("This planning item is outside the tool grant.")]
    Forbidden,
    #[error("The requested planning item was not found.")]
    NotFound,
    #[error("Unable to read planning data.")]
    Unavailable,
}

impl From<DomainError> for ReadError {
    fn from(error: DomainError) -> Self {
        match error {
            DomainError::EntityNotFound { .. } => Self::NotFound,
            DomainError::Forbidden { .. } => Self::Forbidden,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectArgs {
    project_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GoalArgs {
    goal_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ViewArgs {
    project_id: Uuid,
    view_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskArgs {
    project_id: Uuid,
    parent_task_id: Option<Uuid>,
    task_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListArgs {
    project_id: Uuid,
    parent_task_id: Option<Uuid>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

const fn default_limit() -> u32 {
    DEFAULT_PAGE_SIZE
}

fn arguments<T: DeserializeOwned>(json: &str) -> Result<T, ReadError> {
    if json.len() > MAX_ARGUMENT_BYTES || !json.trim_start().starts_with('{') {
        return Err(ReadError::InvalidArguments);
    }
    serde_json::from_str(json).map_err(|_| ReadError::InvalidArguments)
}

fn parent(project_id: Uuid, parent_task_id: Option<Uuid>) -> WorkParent {
    match parent_task_id {
        Some(task_id) => WorkParent::Task {
            project_id,
            task_id,
        },
        None => WorkParent::Project(project_id),
    }
}

pub struct ReadTools<'a> {
    projects: &'a ProjectService,
    work: &'a WorkService,
    goals: &'a GoalService,
    views: &'a ViewService,
}

impl<'a> ReadTools<'a> {
    pub fn new(
        projects: &'a ProjectService,
        work: &'a WorkService,
        goals: &'a GoalService,
        views: &'a ViewService,
    ) -> Self {
        Self {
            projects,
            work,
            goals,
            views,
        }
    }

    pub async fn task(
        &self,
        invocation: Invocation<'_>,
        scope: WorkScope,
    ) -> Result<TaskDetails, ReadError> {
        let owner = invocation.project_owner(scope.parent.project_id())?;
        let task = self.work.get(owner, scope.parent, scope.item_id).await?;
        Ok(TaskDetails::new(scope.parent, task))
    }

    pub async fn goal(
        &self,
        invocation: Invocation<'_>,
        id: Uuid,
    ) -> Result<GoalSummary, ReadError> {
        let owner = invocation.goal_owner(id)?;
        let (goal, counts) = tokio::try_join!(
            self.goals.get(owner, id),
            self.projects.assistant_counts(owner, id)
        )?;
        Ok(GoalSummary::new(goal, counts))
    }

    pub async fn view(
        &self,
        invocation: Invocation<'_>,
        project: Uuid,
        id: Uuid,
    ) -> Result<ViewSummary, ReadError> {
        let owner = invocation.project_owner(project)?;
        let view = self.views.get(owner, project, id).await?;
        Ok(view.into())
    }

    pub async fn project_risk(
        &self,
        invocation: Invocation<'_>,
        project_id: Uuid,
        at: Timestamp,
    ) -> Result<ProjectRiskSummary, ReadError> {
        let owner = invocation.project_owner(project_id)?;
        let project = self.projects.get(owner, project_id).await?;
        let overdue_open_top_level_tasks = if project.fields().archived {
            None
        } else {
            let filter = TaskFilter::parse_at("is:open due:<@today", at)
                .map_err(|_| ReadError::Unavailable)?;
            let page = self
                .work
                .filtered(
                    owner,
                    WorkParent::Project(project_id),
                    filter,
                    PaginationOptions {
                        limit: 1,
                        offset: 0,
                    },
                )
                .await?;
            Some(page.total)
        };
        Ok(ProjectRiskSummary {
            project_id,
            overdue_open_top_level_tasks,
        })
    }

    pub async fn dispatch(
        &self,
        invocation: Invocation<'_>,
        name: &str,
        json: &str,
    ) -> Result<ReadResult, ReadError> {
        if matches!(invocation, Invocation::Disabled) {
            return Err(ReadError::Disabled);
        }
        let tool = ReadTool::ALL
            .into_iter()
            .find(|tool| tool.name() == name)
            .ok_or(ReadError::UnknownTool)?;

        match tool {
            ReadTool::GetProject => {
                let args: ProjectArgs = arguments(json)?;
                let owner = invocation.project_owner(args.project_id)?;
                let project = self.projects.get(owner, args.project_id).await?;
                Ok(ReadResult::Project(ProjectSummary::from(project)))
            }
            ReadTool::GetTask => {
                let args: TaskArgs = arguments(json)?;
                let scope = WorkScope {
                    parent: parent(args.project_id, args.parent_task_id),
                    item_id: args.task_id,
                };
                self.task(invocation, scope).await.map(ReadResult::Task)
            }
            ReadTool::ListTasks => {
                let ListArgs {
                    project_id,
                    parent_task_id,
                    limit,
                    offset,
                } = arguments(json)?;
                if !(1..=MAX_PAGE_SIZE).contains(&limit) || offset > MAX_OFFSET {
                    return Err(ReadError::InvalidArguments);
                }
                let owner = invocation.project_owner(project_id)?;
                let parent = parent(project_id, parent_task_id);
                let page = self
                    .work
                    .list(owner, parent, PaginationOptions { limit, offset })
                    .await?;
                Ok(ReadResult::Tasks(TaskPage {
                    items: page
                        .items
                        .into_iter()
                        .take(limit as usize)
                        .map(|task| TaskSummary::new(parent, task))
                        .collect(),
                    total: page.total,
                    offset,
                }))
            }
            ReadTool::GetProgress => {
                let args: ProjectArgs = arguments(json)?;
                let owner = invocation.project_owner(args.project_id)?;
                let progress = self
                    .work
                    .progress(owner, WorkParent::Project(args.project_id))
                    .await?;
                Ok(ReadResult::Progress(ProgressSummary {
                    project_id: args.project_id,
                    done: progress.done,
                    total: progress.total,
                }))
            }
            ReadTool::GetGoal => {
                let args: GoalArgs = arguments(json)?;
                self.goal(invocation, args.goal_id)
                    .await
                    .map(ReadResult::Goal)
            }
            ReadTool::GetView => {
                let args: ViewArgs = arguments(json)?;
                self.view(invocation, args.project_id, args.view_id)
                    .await
                    .map(ReadResult::View)
            }
            ReadTool::GetProjectRisk => {
                let args: ProjectArgs = arguments(json)?;
                self.project_risk(invocation, args.project_id, Timestamp::now())
                    .await
                    .map(ReadResult::ProjectRisk)
            }
        }
    }
}
