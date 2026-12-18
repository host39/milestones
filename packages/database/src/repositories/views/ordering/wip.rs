use std::collections::BTreeMap;

use milestones_core::{DomainError, DomainResult, Edit, ViewFilter, WipLane, WipLimit};
use sqlx::{Postgres, QueryBuilder, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::views::ordering::filter;
use crate::repositories::views::row::ViewRow;
use crate::repositories::views::write_error;
use crate::repositories::{PgViewRepository, SqliteViewRepository};

pub(in crate::repositories::views) const HAS_LIMITS: &str = "SELECT EXISTS (SELECT 1 FROM board_wip_limits WHERE owner_id=$1 AND project_id=$2 AND view_id=$3)";

pub(in crate::repositories::views) const CLEAR: &str =
    "DELETE FROM board_wip_limits WHERE owner_id=$1 AND project_id=$2 AND view_id=$3";

const LIMITS: &str = "SELECT lane_kind, lane_id, max_items FROM board_wip_limits
      WHERE owner_id=$1 AND project_id=$2 AND view_id=$3 ORDER BY lane_kind, lane_id";

const MEMBERS: &str = "SELECT l.lane_kind, l.lane_id, COUNT(*)
       FROM work_items w JOIN records r USING (owner_id, id, kind)
       LEFT JOIN task_field_values v ON v.owner_id=w.owner_id AND v.project_id=w.project_id
         AND v.task_id=w.id AND v.field_id=";

const CONFIGURED: &str =
    " JOIN board_wip_limits l ON l.owner_id=w.owner_id AND l.project_id=w.project_id
       AND l.view_id=";

const MATCH_LANE: &str =
    " AND (l.lane_kind=w.status OR (l.lane_kind='single_select' AND l.lane_id=v.option_id)
         OR (l.lane_kind='iteration' AND l.lane_id=v.iteration_id)
         OR (l.lane_kind='unassigned' AND v.field_id IS NULL))
       WHERE w.kind='task' AND r.deleted_at IS NULL AND w.owner_id=";

const INSERT: &str =
    "INSERT INTO board_wip_limits (owner_id,project_id,view_id,lane_kind,lane_id,max_items) ";

fn invalid(details: &'static str) -> DomainError {
    DomainError::internal("database.views.wip.invalid", details)
}

macro_rules! wip {
    ($repo:ident, $db:ty, $read:literal) => {
        impl $repo {
            async fn wip_limits(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                view: Uuid,
            ) -> DomainResult<Vec<WipLimit>> {
                let rows = sqlx::query_as::<_, (String, Uuid, i32)>(LIMITS)
                    .bind(owner)
                    .bind(project)
                    .bind(view)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(write_error)?;
                rows.into_iter()
                    .map(|(kind, id, max_items)| {
                        Ok(WipLimit {
                            lane: WipLane::from_key(&kind, id).ok_or_else(|| invalid("column"))?,
                            max_items: u32::try_from(max_items).map_err(|_| invalid("limit"))?,
                        })
                    })
                    .collect()
            }

            pub(in crate::repositories::views) async fn read_wip(
                &self,
                owner: Uuid,
                project: Uuid,
                view: Uuid,
                filter: ViewFilter,
            ) -> DomainResult<(i64, Vec<(WipLimit, u64)>)> {
                let mut tx = self.pool.begin_with($read).await.map_err(write_error)?;
                let current: milestones_core::ProjectView = sqlx::query_as::<_, ViewRow>(Self::GET)
                    .bind(owner)
                    .bind(project)
                    .bind(view)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| DomainError::not_found("View", view.to_string()))?
                    .try_into()?;
                current.require_board()?;
                let filter = filter
                    .resolve(current.filter())
                    .map_err(|err| DomainError::internal("database.views.filter.invalid", err))?;
                Self::validate_filter_fields(&mut tx, owner, project, &filter).await?;
                let limits = Self::wip_limits(&mut tx, owner, project, view).await?;
                let mut query = QueryBuilder::<$db>::new(MEMBERS);
                query
                    .push_bind(current.board_column_field_id())
                    .push(CONFIGURED)
                    .push_bind(view)
                    .push(MATCH_LANE)
                    .push_bind(owner)
                    .push(" AND w.project_id=")
                    .push_bind(project);
                filter::apply(&mut query, &filter, Self::DATE_CAST, Self::NAME_COLLATION);
                let rows = query
                    .push(" GROUP BY l.lane_kind,l.lane_id")
                    .build_query_as::<(String, Uuid, i64)>()
                    .persistent(filter.clauses().is_empty())
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(write_error)?;
                tx.commit().await.map_err(write_error)?;
                let counts: BTreeMap<_, _> = rows
                    .into_iter()
                    .map(|(kind, id, count)| ((kind, id), count))
                    .collect();
                let columns = limits
                    .into_iter()
                    .map(|limit| {
                        let (kind, id) = limit.lane.key();
                        let count = counts
                            .get(&(kind.to_owned(), id))
                            .copied()
                            .unwrap_or_default();
                        Ok((limit, u64::try_from(count).map_err(|_| invalid("count"))?))
                    })
                    .collect::<DomainResult<Vec<_>>>()?;
                Ok((current.record().revision(), columns))
            }

            async fn validate_wip_lane(
                tx: &mut Transaction<'_, $db>,
                view: &milestones_core::ProjectView,
                limit: WipLimit,
            ) -> DomainResult<()> {
                let field = view.board_column_field_id();
                if !limit.lane.supports(field.is_some()) {
                    return Err(DomainError::validation("Choose a column from this Board.")
                        .with_field("limits"));
                }
                let (lookup, value) = match limit.lane {
                    WipLane::SingleSelect(id) => (crate::repositories::fields::sql::OPTION, id),
                    WipLane::Iteration(id) => (crate::repositories::fields::sql::ITERATION, id),
                    _ => return Ok(()),
                };
                let exists = sqlx::query_scalar::<_, bool>(lookup)
                    .bind(view.record().owner())
                    .bind(view.project_id())
                    .bind(field)
                    .bind(value)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(write_error)?;
                if !exists {
                    return Err(DomainError::not_found("Board column", value.to_string()));
                }
                Ok(())
            }

            pub(in crate::repositories::views) async fn save_wip(
                &self,
                project: Uuid,
                edit: Edit,
                limits: Vec<WipLimit>,
            ) -> DomainResult<i64> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                parent.require_view_edit(edit.owner)?;
                let mut view: milestones_core::ProjectView =
                    sqlx::query_as::<_, ViewRow>(Self::GET)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(write_error)?
                        .ok_or_else(|| DomainError::not_found("View", edit.id.to_string()))?
                        .try_into()?;
                view.check_revision(edit)?;
                view.require_board()?;
                let previous = Self::wip_limits(&mut tx, edit.owner, project, edit.id).await?;
                if previous != limits {
                    for &limit in &limits {
                        Self::validate_wip_lane(&mut tx, &view, limit).await?;
                    }
                    sqlx::query(CLEAR)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    if !limits.is_empty() {
                        let mut insert = QueryBuilder::<$db>::new(INSERT);
                        insert.push_values(limits, |mut row, limit| {
                            let (kind, id) = limit.lane.key();
                            row.push_bind(edit.owner)
                                .push_bind(project)
                                .push_bind(edit.id)
                                .push_bind(kind)
                                .push_bind(id)
                                .push_bind(i64::from(limit.max_items));
                        });
                        insert
                            .build()
                            .execute(&mut *tx)
                            .await
                            .map_err(write_error)?;
                    }
                    view.advance_revision(edit)?;
                    Self::save_record(&mut tx, edit, &view).await?;
                    Self::advance(&mut tx, &parent, edit).await?;
                }
                tx.commit().await.map_err(write_error)?;
                Ok(view.record().revision())
            }
        }
    };
}

wip!(
    PgViewRepository,
    Postgres,
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
);
wip!(SqliteViewRepository, Sqlite, "BEGIN");
