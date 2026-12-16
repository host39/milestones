use jiff::Timestamp;
use milestones_core::{DomainError, DomainResult, Edit, Goal, Presentation, Record};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub(crate) struct GoalRow {
    id: Uuid,
    owner_id: Uuid,
    created_at: i64,
    updated_at: i64,
    revision: i64,
    title: String,
    description: String,
    icon: String,
    color: Option<i32>,
    sort_order: i64,
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.goals.row.invalid", error)
}

impl TryFrom<GoalRow> for Goal {
    type Error = DomainError;

    fn try_from(row: GoalRow) -> DomainResult<Self> {
        let record = Record::restore(
            row.owner_id,
            row.id,
            Timestamp::from_microsecond(row.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(row.updated_at).map_err(invalid)?,
            row.revision,
            None,
        )
        .map_err(invalid)?;
        let color = match row.color.map(i32::to_be_bytes) {
            None => None,
            Some([0, red, green, blue]) => Some([red, green, blue]),
            Some(_) => return Err(invalid("color")),
        };
        let fields = Presentation {
            description: row.description,
            icon: row.icon,
            color,
        };
        Goal::restore(
            record,
            &row.title,
            fields,
            u32::try_from(row.sort_order).map_err(invalid)?,
        )
        .map_err(invalid)
    }
}

pub(crate) fn color(fields: &Presentation) -> Option<i32> {
    fields
        .color
        .map(|[red, green, blue]| i32::from_be_bytes([0, red, green, blue]))
}

fn validate_precision(at: Timestamp) -> DomainResult<()> {
    if at.as_nanosecond() % 1_000 != 0 {
        return Err(DomainError::validation(
            "Use microsecond precision for stored timestamps.",
        ));
    }
    Ok(())
}

pub(crate) fn validate_create(owner: Uuid, record: &Record) -> DomainResult<()> {
    if owner != record.owner() {
        return Err(DomainError::forbidden(
            "The goal belongs to another account.",
        ));
    }
    if record.is_deleted() || record.revision() != 1 || record.created_at() != record.updated_at() {
        return Err(DomainError::validation(
            "A new goal must start at revision one and be active.",
        ));
    }
    validate_precision(record.created_at())
}

pub(crate) fn validate_save(edit: Edit, record: &Record) -> DomainResult<()> {
    if edit.owner != record.owner() {
        return Err(DomainError::forbidden(
            "The goal belongs to another account.",
        ));
    }
    if edit.id != record.id()
        || edit.expected_revision < 1
        || edit.expected_revision.checked_add(1) != Some(record.revision())
        || edit.at != record.updated_at()
    {
        return Err(DomainError::business_rule(
            "The goal does not match the requested edit.",
            "STALE_REVISION",
        ));
    }
    validate_precision(record.created_at())?;
    validate_precision(record.updated_at())
}
