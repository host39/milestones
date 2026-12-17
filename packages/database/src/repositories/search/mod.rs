mod index;
mod sql;

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, PaginatedResult, PaginationOptions, SearchHit, SearchQuery,
    SearchRepository, SearchTarget,
};
use sqlx::{Pool, Postgres, QueryBuilder, Sqlite};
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

macro_rules! repository {
    ($name:ident, $db:ty, $lookup:expr, $suffix:literal, $cast:literal) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: Pool<$db>,
        }

        impl $name {
            pub fn new(pool: Pool<$db>) -> Self {
                Self { pool }
            }
        }

        #[async_trait]
        impl SearchRepository for $name {
            async fn search(
                &self,
                owner: Uuid,
                query: SearchQuery,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<SearchHit>> {
                let mut sql = QueryBuilder::<$db>::new("WITH matched AS MATERIALIZED (");
                for (term, prefix) in query.prefixes().iter().enumerate() {
                    if term > 0 {
                        sql.push(" UNION ALL ");
                    }
                    let mut token = String::new();
                    index::encode(prefix, &mut token);
                    token.push_str($suffix);
                    sql.push(sql::SELECT)
                        .push(term)
                        .push($lookup)
                        .push_bind(token)
                        .push($cast)
                        .push(" AND d.owner_id = ")
                        .push_bind(owner);
                }
                sql.push(sql::SCORES)
                    .push(query.prefixes().len())
                    .push(sql::RESULTS)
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
    };
}

repository!(
    PgSearchRepository,
    Postgres,
    sql::POSTGRES,
    ":*",
    " AS tsquery)"
);
repository!(SqliteSearchRepository, Sqlite, sql::SQLITE, "*", "");
