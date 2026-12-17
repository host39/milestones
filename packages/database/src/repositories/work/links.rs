//! The work revision covers its ordered references. Reads use one snapshot,
//! and writers hold the owner, project, parent and item locks until commit.
use milestones_core::{AppLink, AppLinks, DomainError, DomainResult, Record, WorkScope};
use sqlx::{Postgres, QueryBuilder, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::activity::activity_error;
use crate::repositories::record::{HeaderRow, stale};
use crate::repositories::work::{kind, sql};
use crate::repositories::work_scope::scoped;
use crate::repositories::{PgWorkRepository, SqliteWorkRepository};

const READ: &str = "SELECT app, server, remote_id FROM work_links
    WHERE owner_id=$1 AND work_id=$2 ORDER BY position";
const CLEAR: &str = "DELETE FROM work_links WHERE owner_id=$1 AND work_id=$2";
const INSERT: &str = "INSERT INTO work_links
    (owner_id, project_id, work_id, kind, position, app, server, remote_id) ";
const ACTIVITY: &str = "INSERT INTO record_activity
    (owner_id, record_id, kind, user_id, revision, occurred_at, links)
    VALUES ($1, $2, $3, $1, $4, $5, TRUE)";

// Driver diagnostics may include a private peer URL or record identifier.
pub(super) fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal("database.work.links.failed", "Link storage unavailable")
}

fn invalid(_: DomainError) -> DomainError {
    DomainError::internal("database.work.links.invalid", "Invalid saved app link")
}

macro_rules! links {
    ($repo:ident, $db:ty) => {
        impl $repo {
            pub(super) async fn link_target(
                tx: &mut Transaction<'_, $db>,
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
                tx: &mut Transaction<'_, $db>,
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
                    let link = AppLink::new(app.parse().map_err(invalid)?, server, remote)
                        .map_err(invalid)?;
                    links.insert(link).map_err(invalid)?;
                }
                Ok(links)
            }

            pub(super) async fn save_links(
                tx: &mut Transaction<'_, $db>,
                scope: WorkScope,
                next: &Record,
                links: &AppLinks,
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
                // A bounded replacement compacts positions after an unlink.
                sqlx::query(CLEAR)
                    .bind(owner)
                    .bind(work)
                    .execute(&mut **tx)
                    .await
                    .map_err(failed)?;
                if !links.as_slice().is_empty() {
                    let mut insert = QueryBuilder::<$db>::new(INSERT);
                    insert.push_values(
                        (0_i32..).zip(links.as_slice()),
                        |mut row, (index, link)| {
                            row.push_bind(owner)
                                .push_bind(scope.parent.project_id())
                                .push_bind(work)
                                .push_bind(kind)
                                .push_bind(index)
                                .push_bind(link.app().as_str())
                                .push_bind(link.server())
                                .push_bind(link.id());
                        },
                    );
                    insert.build().execute(&mut **tx).await.map_err(failed)?;
                }
                sqlx::query(ACTIVITY)
                    .bind(owner)
                    .bind(work)
                    .bind(kind)
                    .bind(next.revision())
                    .bind(at)
                    .execute(&mut **tx)
                    .await
                    .map_err(activity_error)?;
                Ok(())
            }
        }
    };
}

links!(PgWorkRepository, Postgres);
links!(SqliteWorkRepository, Sqlite);
