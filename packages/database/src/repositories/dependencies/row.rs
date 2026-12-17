use jiff::Timestamp;
use milestones_core::{
    BoxError, Dependency, DependencyId, DependencyScheduleWarning, DomainError, DomainResult,
    Record,
};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub(crate) struct DependencyRow {
    id: Uuid,
    owner_id: Uuid,
    created_at: i64,
    updated_at: i64,
    revision: i64,
    blocker_id: Uuid,
    blocker_kind: String,
    blocked_id: Uuid,
    blocked_kind: String,
}

#[derive(sqlx::FromRow)]
pub(crate) struct ScheduleWarningRow {
    #[sqlx(flatten)]
    dependency: DependencyRow,
    blocker_finish: String,
    blocked_start: String,
}

impl TryFrom<ScheduleWarningRow> for DependencyScheduleWarning {
    type Error = DomainError;

    fn try_from(row: ScheduleWarningRow) -> DomainResult<Self> {
        let blocker_finish = row.blocker_finish.parse().map_err(invalid)?;
        let blocked_start = row.blocked_start.parse().map_err(invalid)?;
        Self::new(
            row.dependency.try_into()?,
            Some(blocker_finish),
            Some(blocked_start),
        )
        .ok_or_else(|| invalid("schedule warning"))
    }
}

pub(crate) fn invalid(error: impl Into<BoxError>) -> DomainError {
    DomainError::internal("database.dependencies.row.invalid", error)
}

pub(crate) fn endpoint(target: DependencyId) -> (Uuid, &'static str) {
    match target {
        DependencyId::Project(id) => (id, "project"),
        DependencyId::Task(id) => (id, "task"),
        DependencyId::Subtask(id) => (id, "subtask"),
    }
}

fn target(id: Uuid, kind: &str) -> DomainResult<DependencyId> {
    match kind {
        "project" => Ok(DependencyId::Project(id)),
        "task" => Ok(DependencyId::Task(id)),
        "subtask" => Ok(DependencyId::Subtask(id)),
        _ => Err(invalid("endpoint kind")),
    }
}

impl TryFrom<DependencyRow> for Dependency {
    type Error = DomainError;

    fn try_from(row: DependencyRow) -> DomainResult<Self> {
        let record = Record::restore(
            row.owner_id,
            row.id,
            Timestamp::from_microsecond(row.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(row.updated_at).map_err(invalid)?,
            row.revision,
            None,
        )
        .map_err(invalid)?;
        Dependency::restore(
            record,
            target(row.blocker_id, &row.blocker_kind)?,
            target(row.blocked_id, &row.blocked_kind)?,
        )
        .map_err(invalid)
    }
}
