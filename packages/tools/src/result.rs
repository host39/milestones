use milestones_core::{ProjectHeader, ProjectStatus, TaskStatus, WorkHeader, WorkParent};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ReadResult {
    Project(ProjectSummary),
    Task(TaskSummary),
    Tasks(TaskPage),
    Progress(ProgressSummary),
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub id: Uuid,
    pub title: String,
    pub status: ProjectState,
    pub archived: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectState {
    Open,
    InProgress,
    Completed,
}

impl From<ProjectHeader> for ProjectSummary {
    fn from(project: ProjectHeader) -> Self {
        Self {
            id: project.id(),
            title: project.fields().title.clone(),
            status: match project.status() {
                ProjectStatus::Open => ProjectState::Open,
                ProjectStatus::InProgress => ProjectState::InProgress,
                ProjectStatus::Completed => ProjectState::Completed,
            },
            archived: project.fields().archived,
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSummary {
    pub id: Uuid,
    pub project_id: Uuid,
    pub parent_task_id: Option<Uuid>,
    pub title: String,
    pub status: TaskState,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    Todo,
    InProgress,
    Done,
}

impl TaskSummary {
    pub(crate) fn new(parent: WorkParent, task: WorkHeader) -> Self {
        Self {
            id: task.id(),
            project_id: parent.project_id(),
            parent_task_id: parent.task_id(),
            title: task.fields().title.clone(),
            status: match task.status() {
                TaskStatus::Todo => TaskState::Todo,
                TaskStatus::InProgress => TaskState::InProgress,
                TaskStatus::Done => TaskState::Done,
            },
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct TaskPage {
    pub items: Vec<TaskSummary>,
    pub total: u64,
    pub offset: u32,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressSummary {
    pub project_id: Uuid,
    pub done: usize,
    pub total: usize,
}
