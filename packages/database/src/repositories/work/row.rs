use milestones_core::{
    DomainError, DomainResult, Estimate, Priority, Progress, Schedule, TaskDetails, TaskStatus,
    WorkFields, WorkHeader, WorkParent,
};

use uuid::Uuid;

use crate::repositories::record::HeaderRow;

#[derive(sqlx::FromRow)]
pub(crate) struct PlanningRow {
    pub(crate) project_id: Uuid,
    pub(crate) parent_id: Option<Uuid>,
    #[sqlx(flatten)]
    pub(crate) item: WorkRow,
}

impl PlanningRow {
    pub(super) fn work(self) -> DomainResult<(WorkParent, WorkHeader)> {
        let parent = self
            .parent_id
            .map_or(WorkParent::Project(self.project_id), |task_id| {
                WorkParent::Task {
                    project_id: self.project_id,
                    task_id,
                }
            });
        Ok((parent, WorkHeader::try_from(self.item)?))
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct WorkRow {
    #[sqlx(flatten)]
    header: HeaderRow,
    status: String,
    title: String,
    description: String,
    priority: String,
    start_date: Option<String>,
    due_date: Option<String>,
    estimate_points: Option<f64>,
    tracked_minutes: Option<i64>,
    sort_order: i64,
    assignees: Vec<Uuid>,
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.work.row.invalid", error)
}

pub(crate) fn status(value: TaskStatus) -> &'static str {
    match value {
        TaskStatus::Todo => "todo",
        TaskStatus::InProgress => "in_progress",
        TaskStatus::Done => "done",
    }
}

pub(crate) fn parse_status(value: &str) -> DomainResult<TaskStatus> {
    match value {
        "todo" => Ok(TaskStatus::Todo),
        "in_progress" => Ok(TaskStatus::InProgress),
        "done" => Ok(TaskStatus::Done),
        _ => Err(invalid("status")),
    }
}

pub(crate) fn priority(value: Priority) -> &'static str {
    match value {
        Priority::Low => "low",
        Priority::Medium => "medium",
        Priority::High => "high",
        Priority::Urgent => "urgent",
    }
}

pub(crate) fn parse_priority(value: &str) -> DomainResult<Priority> {
    match value {
        "low" => Ok(Priority::Low),
        "medium" => Ok(Priority::Medium),
        "high" => Ok(Priority::High),
        "urgent" => Ok(Priority::Urgent),
        _ => Err(invalid("priority")),
    }
}

impl TryFrom<WorkRow> for WorkHeader {
    type Error = DomainError;

    fn try_from(row: WorkRow) -> DomainResult<Self> {
        let priority = parse_priority(&row.priority)?;
        let schedule = Schedule::new(
            row.start_date
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(invalid)?,
            row.due_date
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(invalid)?,
        )
        .map_err(invalid)?;
        let details = TaskDetails {
            description: row.description,
            priority,
            schedule,
            estimate: row
                .estimate_points
                .map(Estimate::new)
                .transpose()
                .map_err(invalid)?,
            tracked_minutes: row
                .tracked_minutes
                .map(u32::try_from)
                .transpose()
                .map_err(invalid)?,
        };
        let fields = WorkFields {
            title: row.title,
            details,
            order: u32::try_from(row.sort_order).map_err(invalid)?,
        };
        let item = WorkHeader::restore(row.header.record()?, fields, parse_status(&row.status)?)
            .map_err(invalid)?;
        Ok(item.with_assignees(row.assignees))
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct Totals {
    pub(crate) total: i64,
    done: i64,
}

impl TryFrom<Totals> for Progress {
    type Error = DomainError;

    fn try_from(row: Totals) -> DomainResult<Self> {
        Ok(Self {
            done: usize::try_from(row.done).map_err(invalid)?,
            total: usize::try_from(row.total).map_err(invalid)?,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct ProjectProgress {
    pub(crate) status: String,
    #[sqlx(flatten)]
    pub(crate) totals: Totals,
}
