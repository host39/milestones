use jiff::Timestamp;
use milestones_core::{
    DomainError, DomainResult, Estimate, Priority, Progress, Record, Schedule, TaskDetails,
    TaskStatus, WorkFields, WorkHeader,
};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub(crate) struct HeaderRow {
    id: Uuid,
    owner_id: Uuid,
    created_at: i64,
    updated_at: i64,
    revision: i64,
}

impl HeaderRow {
    pub(crate) fn record(&self) -> DomainResult<Record> {
        Record::restore(
            self.owner_id,
            self.id,
            Timestamp::from_microsecond(self.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(self.updated_at).map_err(invalid)?,
            self.revision,
            None,
        )
        .map_err(invalid)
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

impl TryFrom<WorkRow> for WorkHeader {
    type Error = DomainError;

    fn try_from(row: WorkRow) -> DomainResult<Self> {
        let priority = match row.priority.as_str() {
            "low" => Priority::Low,
            "medium" => Priority::Medium,
            "high" => Priority::High,
            "urgent" => Priority::Urgent,
            _ => return Err(invalid("priority")),
        };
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
        WorkHeader::restore(row.header.record()?, fields, parse_status(&row.status)?)
            .map_err(invalid)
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
