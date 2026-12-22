//! Select only enabled, live calendars. Each append then rechecks its field
//! revision under the same project lock as manual edits and schedule changes.
use std::time::Duration;

use jiff::{Timestamp, civil::Date};
use milestones_core::{DomainError, DomainResult, Edit, FieldRepository, IterationSchedule};
use tokio::time::timeout;
use uuid::Uuid;

use crate::repositories::PgFieldRepository;
use crate::repositories::fields::{invalid, write_error};

#[derive(sqlx::FromRow)]
struct Candidate {
    owner_id: Uuid,
    project_id: Uuid,
    id: Uuid,
    revision: i64,
    auto_duration_days: i32,
    auto_break_days: i32,
    last_date: String,
    today: String,
    now_micros: i64,
}

impl PgFieldRepository {
    /// One bounded pass, pinned to one database instant even across midnight.
    /// A successful append moves the tail into the future and out of this query.
    pub async fn generate_iterations(&self) -> DomainResult<usize> {
        let due = sqlx::query_as::<_, Candidate>(
            "WITH clock AS (
                SELECT (now() AT TIME ZONE 'UTC')::date AS today,
                       (extract(epoch FROM now()) * 1000000)::bigint AS now_micros
             )
             SELECT f.owner_id, f.project_id, f.id, r.revision,
                    f.auto_duration_days, f.auto_break_days, clock.now_micros,
                    to_char(tail.last_date, 'YYYY-MM-DD') AS last_date,
                    to_char(clock.today, 'YYYY-MM-DD') AS today
             FROM project_fields f
             JOIN records r ON r.owner_id=f.owner_id AND r.id=f.id AND r.kind=f.kind
             JOIN projects p ON p.owner_id=f.owner_id AND p.id=f.project_id
             JOIN records parent ON parent.owner_id=p.owner_id AND parent.id=p.id
             CROSS JOIN clock
             CROSS JOIN LATERAL (
                 SELECT first_date, last_date FROM project_field_iterations
                 WHERE owner_id=f.owner_id AND project_id=f.project_id AND field_id=f.id
                 ORDER BY ordinal DESC LIMIT 1
             ) tail
             WHERE f.auto_duration_days IS NOT NULL AND f.field_type='iteration'
               AND NOT p.archived AND parent.deleted_at IS NULL AND r.deleted_at IS NULL
               AND r.revision < 9223372036854775807 AND r.updated_at <= clock.now_micros
               AND tail.first_date <= clock.today
               AND tail.last_date + f.auto_break_days + f.auto_duration_days <= DATE '9999-12-31'
             ORDER BY tail.first_date, f.id LIMIT 32",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(write_error)?;
        let mut count = 0;
        let mut failure = None;
        for row in due {
            let schedule = IterationSchedule::new(row.auto_duration_days, row.auto_break_days)?;
            let last: Date = row.last_date.parse().map_err(invalid)?;
            let today: Date = row.today.parse().map_err(invalid)?;
            let Some(batch) = schedule.upcoming(last, today) else {
                continue;
            };
            let edit = Edit {
                owner: row.owner_id,
                actor: row.owner_id,
                id: row.id,
                expected_revision: row.revision,
                at: Timestamp::from_microsecond(row.now_micros).map_err(invalid)?,
            };
            // Keep a blocked project from consuming the entire runner timeout.
            // Each field commits independently and the next pass rechecks its tail.
            let append = self.append_iterations(row.project_id, edit, batch);
            let result = timeout(Duration::from_secs(5), append)
                .await
                .unwrap_or_else(|error| {
                    Err(DomainError::internal(
                        "database.iterations.append.timeout",
                        error,
                    ))
                });
            match result {
                Ok((_, items)) => count += items.len(),
                Err(error)
                    if matches!(
                        error.code(),
                        "STALE_REVISION" | "ENTITY_NOT_FOUND" | "PROJECT_ARCHIVED"
                    ) => {}
                Err(error) => failure = Some(error),
            }
        }
        failure.map_or(Ok(count), Err)
    }
}
