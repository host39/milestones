use jiff::Timestamp;
use milestones_core::{DomainError, DomainResult, Goal, Presentation, Record};
use uuid::Uuid;

use crate::repositories::record::rgb;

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
    DomainError::unreadable_record("database.goals.row.invalid", error)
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
        let fields = Presentation {
            description: row.description,
            icon: row.icon,
            color: rgb(row.color).map_err(invalid)?,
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
