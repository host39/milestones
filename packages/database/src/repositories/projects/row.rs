use jiff::Timestamp;
use milestones_core::{
    DomainError, DomainResult, Presentation, ProjectCounts, ProjectFields, ProjectHeader,
    ProjectProgress, ProjectStatus, Record, Schedule,
};
use uuid::Uuid;

use crate::repositories::record::rgb;

#[derive(sqlx::FromRow)]
pub(crate) struct ProjectRow {
    id: Uuid,
    owner_id: Uuid,
    created_at: i64,
    updated_at: i64,
    revision: i64,
    goal_id: Option<Uuid>,
    title: String,
    short_description: String,
    readme: String,
    icon: String,
    color: Option<i32>,
    start_date: Option<String>,
    end_date: Option<String>,
    archived: bool,
    status: String,
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::unreadable_record("database.projects.row.invalid", error)
}

pub(crate) fn status(value: ProjectStatus) -> &'static str {
    match value {
        ProjectStatus::Open => "open",
        ProjectStatus::InProgress => "in_progress",
        ProjectStatus::Completed => "completed",
    }
}

pub(crate) fn parse_status(value: &str) -> DomainResult<ProjectStatus> {
    Ok(match value {
        "open" => ProjectStatus::Open,
        "in_progress" => ProjectStatus::InProgress,
        "completed" => ProjectStatus::Completed,
        _ => return Err(invalid("status")),
    })
}

impl TryFrom<ProjectRow> for ProjectHeader {
    type Error = DomainError;

    fn try_from(row: ProjectRow) -> DomainResult<Self> {
        let record = Record::restore(
            row.owner_id,
            row.id,
            Timestamp::from_microsecond(row.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(row.updated_at).map_err(invalid)?,
            row.revision,
            None,
        )
        .map_err(invalid)?;
        let status = parse_status(&row.status)?;
        let schedule = Schedule::new(
            row.start_date
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(invalid)?,
            row.end_date
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(invalid)?,
        )
        .map_err(invalid)?;
        let fields = ProjectFields {
            title: row.title,
            presentation: Presentation {
                description: row.short_description,
                icon: row.icon,
                color: rgb(row.color).map_err(invalid)?,
            },
            readme: row.readme,
            schedule,
            archived: row.archived,
        };
        ProjectHeader::restore(record, row.goal_id, fields, status).map_err(invalid)
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct ProgressRow {
    id: Uuid,
    done: i64,
    total: i64,
    overdue: i64,
}

impl TryFrom<ProgressRow> for ProjectProgress {
    type Error = DomainError;

    fn try_from(row: ProgressRow) -> DomainResult<Self> {
        let count = |value: i64| {
            u64::try_from(value)
                .map_err(|err| DomainError::internal("database.projects.count.invalid", err))
        };
        Ok(Self {
            id: row.id,
            done: count(row.done)?,
            total: count(row.total)?,
            overdue: count(row.overdue)?,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct WeightedTotals {
    pub(crate) done_points: f64,
    pub(crate) total_points: f64,
}

#[derive(sqlx::FromRow)]
pub(crate) struct Counts {
    open: i64,
    in_progress: i64,
    completed: i64,
}

impl TryFrom<Counts> for ProjectCounts {
    type Error = DomainError;
    fn try_from(row: Counts) -> DomainResult<Self> {
        Ok(Self {
            open: usize::try_from(row.open).map_err(invalid)?,
            in_progress: usize::try_from(row.in_progress).map_err(invalid)?,
            completed: usize::try_from(row.completed).map_err(invalid)?,
        })
    }
}
