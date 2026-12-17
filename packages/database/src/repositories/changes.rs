use async_trait::async_trait;
use milestones_core::{ChangeRepository, DomainError, DomainResult, Record};
use sqlx::{PgPool, SqlitePool};
use uuid::Uuid;

use crate::repositories::record::HeaderRow;

const PAGE: &str = "SELECT c.seq, c.kind, r.owner_id, r.id, r.revision,
        r.created_at, r.updated_at, r.deleted_at
    FROM record_changes c JOIN records r USING (owner_id, id, kind)
    WHERE c.owner_id = $1 AND c.seq > $2 ORDER BY c.seq LIMIT $3";

#[derive(sqlx::FromRow)]
struct ChangeRow {
    seq: i64,
    kind: String,
    #[sqlx(flatten)]
    header: HeaderRow,
    deleted_at: Option<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RecordChange {
    pub seq: i64,
    pub kind: String,
    pub record: Record,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ChangePage {
    pub items: Vec<RecordChange>,
    pub cursor: i64,
    pub more: bool,
}

impl ChangePage {
    fn read(mut rows: Vec<ChangeRow>, after: i64, limit: usize) -> DomainResult<Self> {
        let more = rows.len() > limit;
        rows.truncate(limit);
        let cursor = rows.last().map_or(after, |row| row.seq);
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            items.push(RecordChange {
                seq: row.seq,
                kind: row.kind,
                record: row.header.with_deletion(row.deleted_at)?,
            });
        }
        Ok(Self {
            items,
            cursor,
            more,
        })
    }
}

const CURSOR: &str = "SELECT revision FROM owner_changes WHERE owner_id = $1";

macro_rules! repository {
    ($name:ident, $pool:ty) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: $pool,
        }

        impl $name {
            pub fn new(pool: $pool) -> Self {
                Self { pool }
            }

            /// Read the latest headers in one snapshot. Newer edits move a record
            /// forward, so never advance past the last sequence actually returned.
            pub async fn page(
                &self,
                owner: Uuid,
                after: i64,
                limit: u32,
            ) -> DomainResult<ChangePage> {
                if after < 0 || !(1..=1000).contains(&limit) {
                    return Err(DomainError::validation(
                        "Use a nonnegative cursor and a page size between 1 and 1000.",
                    ));
                }
                let rows = sqlx::query_as::<_, ChangeRow>(PAGE)
                    .bind(owner)
                    .bind(after)
                    .bind(i64::from(limit) + 1)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.changes.page.failed", err))?;
                ChangePage::read(rows, after, limit as usize)
            }
        }

        #[async_trait]
        impl ChangeRepository for $name {
            async fn cursor(&self, owner: Uuid) -> DomainResult<i64> {
                let revision = sqlx::query_scalar::<_, i64>(CURSOR)
                    .bind(owner)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.changes.read.failed", err))?;
                Ok(revision.unwrap_or(0))
            }
        }
    };
}

repository!(PgChangeRepository, PgPool);
repository!(SqliteChangeRepository, SqlitePool);
