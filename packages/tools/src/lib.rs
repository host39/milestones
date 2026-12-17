//! Internal, read-only planning tools shared by trusted adapters.

use milestones_core::{
    DEFAULT_PAGE_SIZE, DomainError, PaginationOptions, ProjectService, WorkParent, WorkService,
};
use serde::{Deserialize, de::DeserializeOwned};
use uuid::Uuid;

mod result;

pub use crate::result::{
    ProgressSummary, ProjectState, ProjectSummary, ReadResult, TaskPage, TaskState, TaskSummary,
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
}

impl ReadTool {
    pub const ALL: [Self; 4] = [
        Self::GetProject,
        Self::GetTask,
        Self::ListTasks,
        Self::GetProgress,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::GetProject => "get_project",
            Self::GetTask => "get_task",
            Self::ListTasks => "list_tasks",
            Self::GetProgress => "get_progress",
        }
    }
}

/// Effective access for this invocation, supplied by the trusted calling adapter.
#[derive(Clone, Copy)]
pub enum Invocation<'a> {
    Disabled,
    ReadOnly { owner: Uuid, projects: &'a [Uuid] },
}

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReadError {
    #[error("Planning tools are disabled.")]
    Disabled,
    #[error("Unknown planning tool.")]
    UnknownTool,
    #[error("Invalid planning tool arguments.")]
    InvalidArguments,
    #[error("This project is outside the tool grant.")]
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
}

impl<'a> ReadTools<'a> {
    pub fn new(projects: &'a ProjectService, work: &'a WorkService) -> Self {
        Self { projects, work }
    }

    pub async fn dispatch(
        &self,
        invocation: Invocation<'_>,
        name: &str,
        json: &str,
    ) -> Result<ReadResult, ReadError> {
        let Invocation::ReadOnly { owner, projects } = invocation else {
            return Err(ReadError::Disabled);
        };
        let tool = ReadTool::ALL
            .into_iter()
            .find(|tool| tool.name() == name)
            .ok_or(ReadError::UnknownTool)?;
        let check_project = |id| {
            if projects.contains(&id) {
                Ok(())
            } else {
                Err(ReadError::Forbidden)
            }
        };

        match tool {
            ReadTool::GetProject => {
                let args: ProjectArgs = arguments(json)?;
                check_project(args.project_id)?;
                let project = self.projects.get(owner, args.project_id).await?;
                Ok(ReadResult::Project(ProjectSummary::from(project)))
            }
            ReadTool::GetTask => {
                let args: TaskArgs = arguments(json)?;
                check_project(args.project_id)?;
                let parent = parent(args.project_id, args.parent_task_id);
                let task = self.work.get(owner, parent, args.task_id).await?;
                Ok(ReadResult::Task(TaskSummary::new(parent, task)))
            }
            ReadTool::ListTasks => {
                let args: ListArgs = arguments(json)?;
                let ListArgs {
                    project_id,
                    parent_task_id,
                    limit,
                    offset,
                } = arguments(json)?;
                if !(1..=MAX_PAGE_SIZE).contains(&limit) || offset > MAX_OFFSET {
                    return Err(ReadError::InvalidArguments);
                }
                check_project(project_id)?;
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
                check_project(args.project_id)?;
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
        }
    }
}
