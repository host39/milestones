//! The work revision covers its ordered references. Reads use one snapshot,
//! and writers hold the owner, project, parent and item locks until commit.
use milestones_core::{
    ActivitySource, AppLink, AppLinks, DomainError, DomainResult, Edit, LinkChange, Record,
    WorkScope,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::PgWorkRepository;
use crate::repositories::activity::activity_error;
use crate::repositories::record::{HeaderRow, stale, validate_save};
use crate::repositories::work::{kind, sql};
use crate::repositories::work_scope::scoped;

const READ: &str = "SELECT app, server, remote_id FROM work_links
    WHERE owner_id=$1 AND work_id=$2 ORDER BY position";
const CLEAR: &str = "DELETE FROM work_links WHERE owner_id=$1 AND work_id=$2";
const INSERT: &str = "INSERT INTO work_links
    (owner_id, project_id, work_id, kind, position, app, server, remote_id, taskies_sync_at) ";
pub(super) const ACTIVITY: &str = "INSERT INTO record_activity
    (owner_id, record_id, kind, user_id, revision, occurred_at, links, source)
    VALUES ($1, $2, $3, $1, $4, $5, TRUE, $6)";

// Driver diagnostics may include a private peer URL or record identifier.
pub(super) fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal("database.work.links.failed", "Link storage unavailable")
}

fn invalid(_: DomainError) -> DomainError {
    DomainError::internal("database.work.links.invalid", "Invalid saved app link")
}

impl PgWorkRepository {
    pub(super) async fn link_target(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        scope: WorkScope,
        query: &'static str,
    ) -> DomainResult<Record> {
        scoped!(sqlx::query_as::<_, HeaderRow>(query), owner, scope)
            .fetch_optional(&mut **tx)
            .await
            .map_err(failed)?
            .ok_or_else(|| DomainError::not_found("Work item", scope.item_id.to_string()))?
            .record()
    }

    pub(super) async fn load_links(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<AppLinks> {
        let rows = sqlx::query_as::<_, (String, String, String)>(READ)
            .bind(owner)
            .bind(id)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?;
        let mut links = AppLinks::default();
        for (app, server, remote) in rows {
            let link =
                AppLink::new(app.parse().map_err(invalid)?, server, remote).map_err(invalid)?;
            links.insert(link).map_err(invalid)?;
        }
        Ok(links)
    }

    /// The caller has already taken the exclusive owner write lock.
    pub(in crate::repositories) async fn apply_peer_reference(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        scope: WorkScope,
        links: AppLinks,
        change: LinkChange,
    ) -> DomainResult<()> {
        let record = Self::link_target(tx, owner, scope, sql::LINK_TARGET).await?;
        let now = jiff::Timestamp::from_microsecond(jiff::Timestamp::now().as_microsecond())
            .map_err(|error| DomainError::internal("database.work.links.clock.invalid", error))?;
        let edit = Edit {
            owner,
            actor: owner,
            id: scope.item_id,
            expected_revision: record.revision(),
            at: now.max(record.updated_at()),
        };
        let added = match &change {
            LinkChange::Add(link) => Some(link.clone()),
            LinkChange::Remove(_) => None,
        };
        let revision = Self::apply_reference(
            tx,
            scope,
            record,
            links,
            edit,
            change,
            Some(ActivitySource::Taskies),
        )
        .await?;
        if let Some(link) = added
            && revision != record.revision()
        {
            Self::mark_taskies_change(tx, owner, scope.item_id, &link).await?;
        }
        Ok(())
    }

    pub(super) async fn apply_reference(
        tx: &mut Transaction<'_, Postgres>,
        scope: WorkScope,
        record: Record,
        links: AppLinks,
        edit: Edit,
        change: LinkChange,
        source: Option<ActivitySource>,
    ) -> DomainResult<i64> {
        let (next, links) = links.apply(record, edit, change)?;
        if next.revision() != record.revision() {
            validate_save(edit, &next, "work item")?;
            Self::save_links(tx, scope, &next, &links, source).await?;
        }
        Ok(next.revision())
    }

    pub(super) async fn mark_taskies_change(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        work: Uuid,
        link: &AppLink,
    ) -> DomainResult<()> {
        let update = sqlx::query(
            "UPDATE work_links SET taskies_sync_at = $1
             WHERE owner_id = $2 AND work_id = $3 AND app = 'taskies' AND server = $4 AND remote_id = $5",
        )
        .bind(jiff::Timestamp::now().as_microsecond())
        .bind(owner)
        .bind(work)
        .bind(link.server())
        .bind(link.id())
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        if update.rows_affected() != 1 {
            return Err(stale());
        }
        Ok(())
    }

    async fn save_links(
        tx: &mut Transaction<'_, Postgres>,
        scope: WorkScope,
        next: &Record,
        links: &AppLinks,
        source: Option<ActivitySource>,
    ) -> DomainResult<()> {
        let owner = next.owner();
        let work = next.id();
        let kind = kind(scope.parent);
        let at = next.updated_at().as_microsecond();
        let result = sqlx::query(sql::ADVANCE)
            .bind(at)
            .bind(owner)
            .bind(work)
            .bind(next.revision() - 1)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        if result.rows_affected() != 1 {
            return Err(stale());
        }
        let last_changes = sqlx::query_as::<_, (String, String, i64)>(
            "SELECT server, remote_id, taskies_sync_at FROM work_links
             WHERE owner_id = $1 AND work_id = $2 AND taskies_sync_at IS NOT NULL",
        )
        .bind(owner)
        .bind(work)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?;
        // A bounded replacement compacts positions after an unlink.
        sqlx::query(CLEAR)
            .bind(owner)
            .bind(work)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        if !links.as_slice().is_empty() {
            let mut insert = QueryBuilder::<Postgres>::new(INSERT);
            insert.push_values((0_i32..).zip(links.as_slice()), |mut row, (index, link)| {
                let last_change = last_changes.iter().find_map(|(server, id, at)| {
                    (link.app() == milestones_core::LinkApp::Taskies
                        && server == link.server()
                        && id == link.id())
                    .then_some(*at)
                });
                row.push_bind(owner)
                    .push_bind(scope.parent.project_id())
                    .push_bind(work)
                    .push_bind(kind)
                    .push_bind(index)
                    .push_bind(link.app().as_str())
                    .push_bind(link.server())
                    .push_bind(link.id())
                    .push_bind(last_change);
            });
            insert.build().execute(&mut **tx).await.map_err(failed)?;
        }
        sqlx::query(
            "DELETE FROM taskies_recurrence s
             WHERE s.owner_id = $1 AND s.work_id = $2
                 AND NOT EXISTS (
                     SELECT 1 FROM work_links l WHERE l.owner_id = s.owner_id
                         AND l.work_id = s.work_id AND l.app = 'taskies'
                         AND l.server = s.server AND l.remote_id = s.remote_id
                 )",
        )
        .bind(owner)
        .bind(work)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        sqlx::query(
            "DELETE FROM taskies_time s
             WHERE s.owner_id = $1 AND s.work_id = $2
                 AND NOT EXISTS (
                     SELECT 1 FROM work_links l WHERE l.owner_id = s.owner_id
                         AND l.work_id = s.work_id AND l.app = 'taskies'
                         AND l.server = s.server AND l.remote_id = s.remote_id
                 )",
        )
        .bind(owner)
        .bind(work)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        sqlx::query(ACTIVITY)
            .bind(owner)
            .bind(work)
            .bind(kind)
            .bind(next.revision())
            .bind(at)
            .bind(source.map(ActivitySource::as_str))
            .execute(&mut **tx)
            .await
            .map_err(activity_error)?;
        Ok(())
    }
}
