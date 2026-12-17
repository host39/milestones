use jiff::Timestamp;
use milestones_core::{DomainError, DomainResult, Edit, Presentation, Record};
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
        self.with_deletion(None)
    }

    pub(crate) fn with_deletion(&self, deleted_at: Option<i64>) -> DomainResult<Record> {
        Record::restore(
            self.owner_id,
            self.id,
            Timestamp::from_microsecond(self.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(self.updated_at).map_err(invalid)?,
            self.revision,
            deleted_at
                .map(Timestamp::from_microsecond)
                .transpose()
                .map_err(invalid)?,
        )
        .map_err(invalid)
    }
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.records.row.invalid", error)
}

pub(crate) fn rgb(value: Option<i32>) -> Result<Option<[u8; 3]>, &'static str> {
    match value.map(i32::to_be_bytes) {
        None => Ok(None),
        Some([0, red, green, blue]) => Ok(Some([red, green, blue])),
        Some(_) => Err("color"),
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

pub(crate) fn validate_create(owner: Uuid, record: &Record, entity: &str) -> DomainResult<()> {
    if owner != record.owner() {
        return Err(DomainError::forbidden(format!(
            "The {entity} belongs to another account."
        )));
    }
    if record.is_deleted() || record.revision() != 1 || record.created_at() != record.updated_at() {
        return Err(DomainError::validation(format!(
            "A new {entity} must start at revision one and be active."
        )));
    }
    validate_precision(record.created_at())
}

pub(crate) fn validate_save(edit: Edit, record: &Record, entity: &str) -> DomainResult<()> {
    if edit.owner != record.owner() {
        return Err(DomainError::forbidden(format!(
            "The {entity} belongs to another account."
        )));
    }
    if edit.id != record.id()
        || edit.expected_revision < 1
        || edit.expected_revision.checked_add(1) != Some(record.revision())
        || edit.at != record.updated_at()
    {
        return Err(DomainError::business_rule(
            format!("The {entity} does not match the requested edit."),
            "STALE_REVISION",
        ));
    }
    validate_precision(record.created_at())?;
    validate_precision(record.updated_at())
}

pub(crate) fn stale() -> DomainError {
    DomainError::business_rule(
        "The record has changed. Reload it before editing.",
        "STALE_REVISION",
    )
}
