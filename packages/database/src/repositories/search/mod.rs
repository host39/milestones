mod index;
mod sql;

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, PaginatedResult, PaginationOptions, SearchHit, SearchQuery,
    SearchRepository, SearchTarget,
};
use sqlx::{PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

pub(crate) use crate::repositories::search::index::{SearchWriter, terms};

#[derive(sqlx::FromRow)]
struct Row {
    total: i64,
    id: Option<Uuid>,
    title: Option<String>,
    revision: Option<i64>,
    kind_order: Option<i32>,
    project_id: Option<Uuid>,
}

fn invalid() -> DomainError {
    DomainError::internal("database.search.row.invalid", "Unexpected search result")
}

fn results(rows: Vec<Row>) -> DomainResult<PaginatedResult<SearchHit>> {
    let total = u64::try_from(rows.first().ok_or_else(invalid)?.total).map_err(|_| invalid())?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(id) = row.id else {
            continue;
        };
        let target = match (row.kind_order, row.project_id) {
            (Some(1), None) => SearchTarget::Goal,
            (Some(2), None) => SearchTarget::Project,
            (Some(3), Some(project_id)) => SearchTarget::Task { project_id },
            _ => return Err(invalid()),
        };
        items.push(SearchHit {
            target,
            id,
            title: row.title.ok_or_else(invalid)?,
            revision: row.revision.ok_or_else(invalid)?,
        });
    }
    Ok(PaginatedResult { items, total })
}

#[derive(Clone, Debug)]
pub struct PgSearchRepository {
    pool: PgPool,
}

impl PgSearchRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl SearchRepository for PgSearchRepository {
    async fn search(
        &self,
        owner: Uuid,
        query: SearchQuery,
        projects: Option<&[Uuid]>,
        include_goals: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SearchHit>> {
        let mut sql = QueryBuilder::<Postgres>::new("WITH matched AS MATERIALIZED (");
        for (term, prefix) in query.prefixes().iter().enumerate() {
            if term > 0 {
                sql.push(" UNION ALL ");
            }
            let mut token = String::new();
            index::encode(prefix, &mut token);
            token.push_str(":*");
            sql.push(sql::SELECT)
                .push(term)
                .push(sql::MATCH)
                .push_bind(token)
                .push(" AS tsquery)")
                .push(" AND d.owner_id = ")
                .push_bind(owner);
        }
        sql.push(sql::SCORES)
            .push(query.prefixes().len())
            .push(sql::RESULTS);
        if let Some(projects) = projects {
            sql.push(" WHERE (kind_order = 1 AND ")
                .push_bind(include_goals)
                .push(") OR (kind_order <> 1 AND COALESCE(project_id, id) = ANY(")
                .push_bind(projects)
                .push("))");
        }
        sql.push(sql::PAGE_START)
            .push_bind(i64::from(page.limit))
            .push(" OFFSET ")
            .push_bind(i64::from(page.offset))
            .push(sql::PAGE);
        let rows = sql
            .build_query_as::<Row>()
            .fetch_all(&self.pool)
            .await
            .map_err(|err| DomainError::internal("database.search.read.failed", err))?;
        results(rows)
    }
}
