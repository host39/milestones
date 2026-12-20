use milestones_core::{
    DomainError, DomainResult, Iteration, IterationProgress, PaginatedResult, PaginationOptions,
    ViewFilter,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use tokio::time::Instant;
use uuid::Uuid;

use crate::repositories::PgViewRepository;
use crate::repositories::views::ordering::aggregates::deadline;
use crate::repositories::views::ordering::{read_error, sql};

const DEFINED: &str = "
    FROM project_field_iterations i
    JOIN project_fields f ON f.owner_id = i.owner_id AND f.project_id = i.project_id AND f.id = i.field_id
    JOIN records fr ON fr.owner_id = f.owner_id AND fr.id = f.id AND fr.kind = 'project_field'
    WHERE i.owner_id = ";

#[derive(sqlx::FromRow)]
struct Row {
    field_id: Uuid,
    field_title: String,
    id: Uuid,
    name: Option<String>,
    ordinal: i32,
    duration_days: i32,
    first_date: String,
    last_date: String,
    planned: i64,
    done: i64,
}

impl Row {
    fn progress(self) -> DomainResult<IterationProgress> {
        let invalid = |field| DomainError::internal("database.views.iterations.invalid", field);
        Ok(IterationProgress {
            field_id: self.field_id,
            field_title: self.field_title,
            iteration: Iteration {
                id: self.id,
                name: self.name,
                ordinal: self.ordinal,
                duration_days: self.duration_days,
                first_date: self.first_date.parse().map_err(|_| invalid("first date"))?,
                last_date: self.last_date.parse().map_err(|_| invalid("last date"))?,
            },
            planned: u64::try_from(self.planned).map_err(|_| invalid("planned count"))?,
            done: u64::try_from(self.done).map_err(|_| invalid("done count"))?,
        })
    }
}

impl PgViewRepository {
    pub(in crate::repositories::views) async fn read_iteration_progress(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<IterationProgress>)> {
        let until = Instant::now() + deadline::BUDGET;
        deadline::run(until, async {
            let mut read = deadline::Read::new(self.pool.acquire().await.map_err(read_error)?);
            let tx = read.begin(until).await?;
            let result = Self::iteration_snapshot(tx, owner, project, view, filter, page).await;
            read.reset();
            result
        })
        .await
    }

    async fn iteration_snapshot(
        mut tx: Transaction<'_, Postgres>,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<IterationProgress>)> {
        let (settings, filter) = Self::resolve_tasks(&mut tx, owner, project, view, filter).await?;
        let mut count = QueryBuilder::new("SELECT count(*)");
        define_cycles(&mut count, owner, project);
        let total: i64 = count
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(read_error)?;

        let mut query = QueryBuilder::new(
            "WITH selected AS (
                SELECT i.field_id, f.title AS field_title, i.id, i.name, i.ordinal,
                       i.duration_days, i.first_date, i.last_date",
        );
        define_cycles(&mut query, owner, project);
        query
            .push(" ORDER BY i.first_date DESC, i.field_id, i.ordinal DESC LIMIT ")
            .push_bind(i64::from(page.limit))
            .push(" OFFSET ")
            .push_bind(i64::from(page.offset))
            .push(
                "), counts AS (
                    SELECT v.field_id, v.iteration_id, count(*) AS planned,
                           count(*) FILTER (WHERE w.status = 'done') AS done",
            )
            .push(sql::ROWS)
            .push(
                " JOIN task_field_values v ON v.owner_id = w.owner_id
                   AND v.project_id = w.project_id AND v.task_id = w.id
                 JOIN selected s ON s.field_id = v.field_id AND s.id = v.iteration_id",
            );
        Self::restrict_tasks(&mut query, owner, project, &filter);
        query.push(
            " GROUP BY v.field_id, v.iteration_id)
              SELECT s.field_id, s.field_title, s.id, s.name, s.ordinal, s.duration_days,
                     to_char(s.first_date, 'YYYY-MM-DD') AS first_date,
                     to_char(s.last_date, 'YYYY-MM-DD') AS last_date,
                     coalesce(c.planned, 0) AS planned, coalesce(c.done, 0) AS done
              FROM selected s
              LEFT JOIN counts c ON c.field_id = s.field_id AND c.iteration_id = s.id
              ORDER BY s.first_date DESC, s.field_id, s.ordinal DESC",
        );
        let rows = query
            .build_query_as::<Row>()
            .persistent(filter.clauses().is_empty())
            .fetch_all(&mut *tx)
            .await
            .map_err(read_error)?;
        tx.commit().await.map_err(read_error)?;
        let items = rows
            .into_iter()
            .map(Row::progress)
            .collect::<DomainResult<_>>()?;
        Ok((
            settings.revision,
            PaginatedResult {
                items,
                total: total as u64,
            },
        ))
    }
}

fn define_cycles(query: &mut QueryBuilder<Postgres>, owner: Uuid, project: Uuid) {
    query
        .push(DEFINED)
        .push_bind(owner)
        .push(" AND i.project_id = ")
        .push_bind(project)
        .push(" AND fr.deleted_at IS NULL");
}
