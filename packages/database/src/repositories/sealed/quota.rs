//! Count the stored envelope text, including its key ID. The same owner can
//! have simultaneous editors in different spaces, so a space lock alone is
//! insufficient. Acquire owner rows in a stable order before measuring.

use milestones_core::domains::sealed::SealedChange;
use milestones_core::{DomainError, DomainResult};
use sqlx::{Postgres, Transaction};

use crate::repositories::sealed::{Columns, failed, invalid};

const LOCK: &str = "SELECT owner_id FROM sealed_accounts
    WHERE owner_id IN (SELECT owner_id FROM sealed_spaces WHERE id = ANY($1))
    ORDER BY owner_id FOR NO KEY UPDATE";

const OVER_LIMIT: &str = "WITH growth AS (
    SELECT s.owner_id, SUM(c.bytes - COALESCE(octet_length(r.kid), 0)
        - COALESCE(octet_length(r.sealed), 0)) AS delta
    FROM unnest($1::uuid[], $2::text[], $3::uuid[], $4::bigint[]) AS c(space, kind, id, bytes)
    JOIN sealed_spaces s ON s.id = c.space
    LEFT JOIN sealed_records r ON r.space_id = c.space AND r.kind = c.kind AND r.id = c.id
    GROUP BY s.owner_id
)
SELECT EXISTS (SELECT FROM growth g WHERE delta > 0 AND delta + (
    SELECT COALESCE(SUM(octet_length(r.kid) + octet_length(r.sealed)), 0)
    FROM sealed_records r JOIN sealed_spaces s ON s.id = r.space_id
    WHERE s.owner_id = g.owner_id
) > $5::bigint)";

fn exceeded() -> DomainError {
    DomainError::business_rule(
        "This change would exceed the account’s encrypted record storage limit.",
        "SEALED_QUOTA_EXCEEDED",
    )
}

pub(super) fn conversion(records: &[SealedChange], mut remaining: u64) -> DomainResult<()> {
    for record in records.iter().filter_map(|change| change.content.as_ref()) {
        remaining = remaining
            .checked_sub((record.kid.len() + record.data.len()) as u64)
            .ok_or_else(exceeded)?;
    }
    Ok(())
}

pub(super) async fn changes(
    tx: &mut Transaction<'_, Postgres>,
    columns: &Columns<'_>,
    limit: u64,
) -> DomainResult<()> {
    let sizes = columns
        .kids
        .iter()
        .zip(&columns.sealed)
        .map(|(key, data)| (key.map_or(0, str::len) + data.map_or(0, str::len)) as i64)
        .collect::<Vec<_>>();
    sqlx::query(LOCK)
        .bind(&columns.spaces)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    // READ COMMITTED refreshes the snapshot after any other writer finishes.
    let over = sqlx::query_scalar::<_, bool>(OVER_LIMIT)
        .bind(&columns.spaces)
        .bind(&columns.kinds)
        .bind(&columns.ids)
        .bind(&sizes)
        .bind(i64::try_from(limit).map_err(invalid)?)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?;
    if over {
        return Err(exceeded());
    }
    Ok(())
}
