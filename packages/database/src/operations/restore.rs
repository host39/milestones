//! Finish restoring an installation before its server or workers start.

use milestones_core::BoxError;

use crate::DbPool;

/// Ends restored temporary access and resets encrypted synchronization histories atomically.
pub async fn end_access(db: &DbPool) -> Result<(), BoxError> {
    let mut transaction = db.begin().await?;
    rsauth::end_restored_access(&mut transaction).await?;
    sqlx::query(
        "UPDATE sealed_spaces
         SET previous_history = history, history = gen_random_uuid(), restore_seq = seq",
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}
