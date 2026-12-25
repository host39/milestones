use jiff::Timestamp;
use milestones_core::{DomainError, DomainResult, Presentation, Record};
pub(crate) use milestones_core::{stale, validate_create, validate_save};
use uuid::Uuid;

/// The trigger and its concurrent-insert unique index report the same constraint.
pub(crate) fn reserved(error: &sqlx::Error) -> bool {
    error.as_database_error().and_then(|db| db.constraint()) == Some("record_reservations_id")
}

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
