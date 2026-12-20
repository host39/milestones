//! Taskies applies exact-sequence changes through the native work repository.

use std::collections::{HashMap, HashSet};

use milestones_core::domains::taskies::{
    Accepted, Fields, Kind, MAX_PULL, MAX_PUSH, PullRecord, ReferencePush, Rejected, SyncPage,
    cursor,
};
use milestones_core::{DomainError, DomainResult, WorkParent, WorkScope};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::taskies::{PgTaskiesPull, Row, page, read_rows};
use crate::repositories::{PgWorkRepository, owner::OwnerWrite, work::PeerEdit};

fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal(
        "database.taskies.push.failed",
        "Taskies sync storage unavailable",
    )
}

fn targets(push: &[ReferencePush]) -> DomainResult<Vec<Uuid>> {
    if push.is_empty() || push.len() > MAX_PUSH {
        return Err(DomainError::validation(
            "Send between one and 20 reference changes.",
        ));
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for change in push {
        if !seen.insert((&change.kind, &change.id)) {
            return Err(DomainError::validation(
                "Send each sync record only once per request.",
            ));
        }
        if let Some(id) = native_task_id(change) {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn native_task_id(change: &ReferencePush) -> Option<Uuid> {
    if change.kind != "tasks" {
        return None;
    }
    let id = Uuid::parse_str(&change.id).ok()?;
    (id.to_string() == change.id).then_some(id)
}

async fn apply(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    change: ReferencePush,
    current: Option<PullRecord>,
) -> DomainResult<Result<Uuid, Rejected>> {
    let invalid = || Rejected::Invalid {
        kind: change.kind.clone(),
        id: change.id.clone(),
    };
    let Some(current) = current else {
        return Ok(Err(invalid()));
    };
    if change.base != Some(current.sequence) || current.fields.is_none() {
        return Ok(Err(Rejected::Conflict(Box::new(current))));
    }
    let recurrence = change.recurrence(&current);
    let edit = change
        .completion(&current)
        .map(PeerEdit::Status)
        .zip(change.completion_for.as_ref())
        .or_else(|| {
            change
                .title(&current)
                .map(PeerEdit::Title)
                .zip(change.title_for.as_ref())
        })
        .or_else(|| {
            change
                .notes(&current)
                .map(PeerEdit::Notes)
                .zip(change.notes_for.as_ref())
        })
        .or_else(|| {
            change
                .planning(&current)
                .map(|(planning, reference)| (PeerEdit::Planning(planning), reference))
        });
    let edit = edit.or_else(|| {
        change
            .deletion(&current)
            .map(|reference| (PeerEdit::Delete, reference))
    });
    let reference = (change.deletion_for.is_none()
        && change.completion_for.is_none()
        && change.title_for.is_none()
        && change.notes_for.is_none()
        && change.planning_for.is_none())
    .then(|| change.change(&current))
    .flatten();
    let Some(Fields::Task {
        project,
        parent,
        links,
        ..
    }) = current.fields
    else {
        return Ok(Err(invalid()));
    };
    let parent = parent.map_or(WorkParent::Project(project), |task_id| WorkParent::Task {
        project_id: project,
        task_id,
    });
    let id = current.id;
    let scope = WorkScope {
        parent,
        item_id: id,
    };
    if let Some((link, summary)) = recurrence {
        PgWorkRepository::apply_peer_recurrence(tx, owner, scope, link, summary).await?;
    } else if let Some((edit, link)) = edit {
        PgWorkRepository::apply_peer_edit(tx, owner, scope, link, edit).await?;
    } else if let Some(delta) = reference {
        PgWorkRepository::apply_peer_reference(tx, owner, scope, links, delta).await?;
    } else {
        return Ok(Err(invalid()));
    }
    Ok(Ok(id))
}

impl PgTaskiesPull {
    pub(super) async fn write_references(
        &self,
        owner: Uuid,
        after: i64,
        push: Vec<ReferencePush>,
        task: Option<Uuid>,
    ) -> DomainResult<SyncPage> {
        let after = cursor(after)?;
        let ids = targets(&push)?;
        if task.is_none()
            && push.iter().any(|change| {
                change.completion_for.is_some()
                    || change.title_for.is_some()
                    || change.notes_for.is_some()
                    || change.planning_for.is_some()
                    || change.deletion_for.is_some()
            })
        {
            return Err(DomainError::validation(
                "Select one task for the scoped sync change.",
            ));
        }
        if let Some(task) = task
            && (push.len() != 1 || ids != [task])
        {
            return Err(DomainError::validation(
                "The sync change must match the selected task.",
            ));
        }
        let mut tx = self
            .pool
            .begin_exclusive_write(owner)
            .await
            .map_err(failed)?;
        let head = sqlx::query_scalar::<_, i64>(
            "SELECT coalesce((SELECT revision FROM owner_changes WHERE owner_id = $1), 0)",
        )
        .bind(owner)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if after > head {
            return Err(DomainError::validation(
                "The sync cursor is ahead of this account.",
            ));
        }

        let mut current = HashMap::new();
        if !ids.is_empty() {
            let rows = read_rows(&mut *tx, owner, 0, MAX_PUSH as i64, &[], &ids, None).await?;
            for record in rows.into_iter().map(Row::record) {
                let record = record?;
                if record.kind == Kind::Task {
                    current.insert(record.id, record);
                }
            }
        }

        let mut written = Vec::new();
        let mut rejected = Vec::new();
        for change in push {
            let matching = native_task_id(&change).and_then(|id| current.remove(&id));
            match apply(&mut tx, owner, change, matching).await? {
                Ok(id) => written.push(id),
                Err(rejection) => rejected.push(rejection),
            }
        }

        // Native writers allocate sequences at commit. Materialize ours inside
        // the owner lock so accepted and pulled rows describe one transaction.
        sqlx::query("SET CONSTRAINTS advance_owner_cursor IMMEDIATE")
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        let positions = sqlx::query_as::<_, (Uuid, i64)>(
            "SELECT id, seq FROM record_changes WHERE owner_id = $1 AND id = ANY($2) ORDER BY seq",
        )
        .bind(owner)
        .bind(&written)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        let accepted = positions
            .into_iter()
            .map(|(id, sequence)| {
                Ok(Accepted {
                    id,
                    sequence: cursor(sequence)?,
                })
            })
            .collect::<DomainResult<Vec<_>>>()?;
        let rows = read_rows(
            &mut *tx,
            owner,
            after,
            i64::from(MAX_PULL) + 1,
            &written,
            task.as_slice(),
            None,
        )
        .await?;
        let mut page = page(after, rows)?;
        if !page.more
            && let Some(last) = accepted.last()
        {
            page.cursor = page.cursor.max(last.sequence);
        }
        tx.commit().await.map_err(failed)?;
        Ok(SyncPage {
            page,
            accepted,
            rejected,
        })
    }
}
