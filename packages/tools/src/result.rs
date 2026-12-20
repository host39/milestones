use milestones_core::{
    Goal, ProjectCounts, ProjectHeader, ProjectStatus, ProjectView, TaskStatus, ViewLayout,
    WorkHeader, WorkParent,
};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ReadResult {
    Project(ProjectSummary),
    Task(TaskDetails),
    Tasks(TaskPage),
    Progress(ProgressSummary),
    Goal(GoalSummary),
    View(ViewSummary),
    ProjectRisk(ProjectRiskSummary),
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
pub struct TaskDetails {
    #[serde(flatten)]
    pub summary: TaskSummary,
    pub start: Option<String>,
    pub end: Option<String>,
}

impl TaskDetails {
    pub(crate) fn new(parent: WorkParent, task: WorkHeader) -> Self {
        let schedule = task.fields().details.schedule;
        Self {
            summary: TaskSummary::new(parent, task),
            start: schedule.start().map(|date| date.to_string()),
            end: schedule.end().map(|date| date.to_string()),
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

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSummary {
    pub id: Uuid,
    pub title: String,
    pub project_counts: ProjectCountSummary,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCountSummary {
    pub open: usize,
    pub in_progress: usize,
    pub completed: usize,
}

impl GoalSummary {
    pub(crate) fn new(goal: Goal, counts: ProjectCounts) -> Self {
        Self {
            id: goal.id(),
            title: goal.title().to_owned(),
            project_counts: ProjectCountSummary {
                open: counts.open,
                in_progress: counts.in_progress,
                completed: counts.completed,
            },
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewSummary {
    pub id: Uuid,
    pub project_id: Uuid,
    pub title: String,
    pub layout: SavedViewLayout,
    pub filter: String,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedViewLayout {
    Table,
    Board,
    Roadmap,
}

impl From<ProjectView> for ViewSummary {
    fn from(view: ProjectView) -> Self {
        Self {
            id: view.id(),
            project_id: view.project_id(),
            title: view.title().to_owned(),
            layout: match view.layout() {
                ViewLayout::Table => SavedViewLayout::Table,
                ViewLayout::Board => SavedViewLayout::Board,
                ViewLayout::Roadmap => SavedViewLayout::Roadmap,
            },
            filter: view.filter().to_owned(),
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRiskSummary {
    pub project_id: Uuid,
    /// Counts unfinished top-level tasks due before today in UTC. None for archived projects.
    pub overdue_open_top_level_tasks: Option<u64>,
}
