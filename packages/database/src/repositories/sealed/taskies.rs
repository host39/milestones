//! Tie one selected Taskies field edit to the exact sealed write that accepted it.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future;

use milestones_core::domains::sealed::{RecordKind, SealedChange, Space};
use milestones_core::domains::taskies::TaskiesFeed;
use milestones_core::{DomainResult, stale};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::sealed::failed;

struct Edit {
    owner: Uuid,
    task: Uuid,
    spaces: BTreeMap<Uuid, (Uuid, i64)>,
    committed: Cell<Option<i64>>,
}

tokio::task_local! {
    static EDIT: Edit;
}

/// This scope follows the existing authenticated hosted request through the sealed
/// router. Ordinary pushes and reads do not request a receipt.
pub async fn with_taskies_edit<T>(
    owner: Uuid,
    task: Uuid,
    before: &TaskiesFeed,
    write: impl Future<Output = T>,
) -> (T, Option<(Uuid, i64)>) {
    let edit = Edit {
        owner,
        task,
        spaces: before.spaces.clone(),
        committed: Cell::new(None),
    };
    EDIT.scope(edit, async {
        let result = write.await;
        let receipt = EDIT.with(|edit| edit.committed.get().map(|seq| (edit.task, seq)));
        (result, receipt)
    })
    .await
}

/// Recheck the snapshot that supplied the exact base, including label assignments.
/// The owner row is locked until commit.
pub(super) fn selected(owner: Uuid, current: &[Space]) -> DomainResult<Option<Uuid>> {
    EDIT.try_with(|edit| {
        let mut owned = current.iter().filter(|space| space.owner == owner);
        if owner != edit.owner
            || edit.committed.get().is_some()
            || owned.clone().count() != edit.spaces.len()
            || owned.any(|space| edit.spaces.get(&space.id) != Some(&(space.history, space.seq)))
        {
            return Err(stale());
        }
        Ok(Some(edit.task))
    })
    .unwrap_or(Ok(None))
}

pub(super) async fn position(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    task: Uuid,
    changes: &[SealedChange],
) -> DomainResult<Option<i64>> {
    let mut tasks = changes
        .iter()
        .filter(|row| row.kind == RecordKind::Work && row.id == task);
    let Some(change) = tasks.next() else {
        return Ok(None);
    };
    if change.removed || tasks.next().is_some() {
        return Err(stale());
    }
    let rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT r.space_id, r.version, r.feed_position FROM sealed_records r
         JOIN sealed_spaces s ON s.id=r.space_id
         WHERE s.owner_id=$1 AND r.kind='work' AND r.id=$2 AND NOT r.removed LIMIT 2",
    )
    .bind(owner)
    .bind(task)
    .fetch_all(&mut **tx)
    .await
    .map_err(failed)?;
    match rows.as_slice() {
        [(space, version, seq)] if *space == change.space && *version == change.version => {
            Ok(Some(*seq))
        }
        _ => Err(stale()),
    }
}

pub(super) fn committed(seq: i64) {
    EDIT.with(|edit| edit.committed.set(Some(seq)));
}
