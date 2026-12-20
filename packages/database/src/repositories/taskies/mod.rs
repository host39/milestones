use async_trait::async_trait;
use milestones_core::domains::taskies::{
    Accepted, Fields, Kind, MAX_PULL, PairedTaskCreate, PullPage, PullRecord, RecurrenceSummary,
    ReferencePush, SyncPage, TaskiesRepository, cursor,
};
use milestones_core::{AppLink, AppLinks, DomainError, DomainResult, Priority};
use sqlx::types::Json;
use sqlx::{Executor, PgPool, Postgres};
use uuid::Uuid;

use crate::repositories::{PgWorkRepository, owner::OwnerWrite};

mod push;

const PULL: &str = include_str!("pull.sql");

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    seq: i64,
    created_at: i64,
    updated_at: i64,
    deleted: bool,
    title: Option<String>,
    archived: Option<bool>,
    project_id: Option<Uuid>,
    parent_id: Option<Uuid>,
    description: Option<String>,
    start_date: Option<String>,
    due_date: Option<String>,
    priority: Option<String>,
    sort_order: Option<i64>,
    completed_at: Option<i64>,
    labels: Vec<Uuid>,
    links: Json<Vec<[String; 3]>>,
}

fn invalid() -> DomainError {
    DomainError::internal("database.taskies.record.invalid", "Invalid planning record")
}

impl Row {
    fn task(&mut self, title: String) -> DomainResult<Fields> {
        let priority = match self.priority.as_deref() {
            Some("urgent") => Priority::Urgent,
            Some("high") => Priority::High,
            Some("medium") => Priority::Medium,
            Some("low") => Priority::Low,
            _ => return Err(invalid()),
        };
        let mut links = AppLinks::default();
        for [app, server, id] in self.links.0.drain(..) {
            links
                .insert(
                    AppLink::new(app.parse().map_err(|_| invalid())?, server, id)
                        .map_err(|_| invalid())?,
                )
                .map_err(|_| invalid())?;
        }
        Ok(Fields::Task {
            project: self.project_id.ok_or_else(invalid)?,
            parent: self.parent_id,
            title,
            notes: self.description.take().ok_or_else(invalid)?,
            start: self.start_date.take(),
            due: self.due_date.take(),
            priority,
            completed_at: self.completed_at.map(|at| at.div_euclid(1000)),
            order: self.sort_order.ok_or_else(invalid)?,
            labels: std::mem::take(&mut self.labels),
            links,
        })
    }

    fn record(mut self) -> DomainResult<PullRecord> {
        let kind = match self.kind.as_str() {
            "project" => Kind::Project,
            "task" | "subtask" => Kind::Task,
            "label" => Kind::Label,
            _ => return Err(invalid()),
        };
        let fields = if self.deleted {
            None
        } else {
            let title = self.title.take().ok_or_else(invalid)?;
            Some(match kind {
                Kind::Project => Fields::Project {
                    title,
                    archived: self.archived.ok_or_else(invalid)?,
                },
                Kind::Task => self.task(title)?,
                Kind::Label => Fields::Label { name: title },
            })
        };
        Ok(PullRecord {
            id: self.id,
            kind,
            sequence: cursor(self.seq).map_err(|_| invalid())?,
            created_at: self.created_at.div_euclid(1000),
            updated_at: self.updated_at.div_euclid(1000),
            fields,
        })
    }
}

#[derive(Clone, Debug)]
pub struct PgTaskiesPull {
    pool: PgPool,
}

impl PgTaskiesPull {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn create_failed(_: sqlx::Error) -> DomainError {
    DomainError::internal(
        "database.taskies.create.failed",
        "Taskies task creation unavailable",
    )
}

#[async_trait]
impl TaskiesRepository for PgTaskiesPull {
    async fn last_changes(
        &self,
        owner: Uuid,
        task: Uuid,
        revision: i64,
    ) -> DomainResult<Vec<(String, String, jiff::Timestamp)>> {
        let rows = sqlx::query_as::<_, (String, String, i64)>(
            "SELECT l.server, l.remote_id, l.taskies_sync_at FROM work_links l
             JOIN records r ON r.owner_id = l.owner_id AND r.id = l.work_id AND r.kind = l.kind
             WHERE l.owner_id = $1 AND l.work_id = $2 AND r.revision = $3 AND r.deleted_at IS NULL
                 AND l.app = 'taskies' AND l.taskies_sync_at IS NOT NULL
             ORDER BY l.position",
        )
        .bind(owner)
        .bind(task)
        .bind(revision)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| {
            DomainError::internal(
                "database.taskies.last_changes.failed",
                "Taskies link storage unavailable",
            )
        })?;
        rows.into_iter()
            .map(|(server, id, at)| {
                let at = jiff::Timestamp::from_microsecond(at).map_err(|error| {
                    DomainError::internal("database.taskies.last_change.invalid", error)
                })?;
                Ok((server, id, at))
            })
            .collect()
    }

    async fn recurrence_summaries(
        &self,
        owner: Uuid,
        task: Uuid,
    ) -> DomainResult<Vec<(String, String, RecurrenceSummary)>> {
        let rows = sqlx::query_as::<_, (String, String, Json<RecurrenceSummary>)>(
            "SELECT DISTINCT s.server, s.remote_id, s.summary
             FROM taskies_recurrence s
             JOIN work_links l ON l.owner_id = s.owner_id AND l.work_id = s.work_id
                 AND l.app = 'taskies' AND l.server = s.server AND l.remote_id = s.remote_id
             WHERE s.owner_id = $1 AND s.work_id = $2
                 AND NOT EXISTS (SELECT 1 FROM work_links
                     WHERE owner_id = $1 AND work_id = $2 AND app = 'habits')",
        )
        .bind(owner)
        .bind(task)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| {
            DomainError::internal(
                "database.taskies.recurrence.failed",
                "Taskies recurrence storage unavailable",
            )
        })?;
        Ok(rows
            .into_iter()
            .map(|(server, id, summary)| (server, id, summary.0))
            .collect())
    }

    async fn create_task(&self, owner: Uuid, request: PairedTaskCreate) -> DomainResult<Accepted> {
        let id = request.id;
        let mut tx = self
            .pool
            .begin_exclusive_write(owner)
            .await
            .map_err(create_failed)?;
        PgWorkRepository::apply_peer_create(&mut tx, owner, request).await?;
        tx.commit().await.map_err(create_failed)?;
        // The native deferred trigger assigns the sync sequence at commit.
        let record = self
            .pull_task(owner, 0, id)
            .await?
            .records
            .into_iter()
            .next()
            .filter(|record| record.fields.is_some())
            .ok_or_else(|| DomainError::not_found("Milestones task", id.to_string()))?;
        Ok(Accepted {
            id,
            sequence: record.sequence,
        })
    }

    async fn pull(&self, owner: Uuid, after: i64) -> DomainResult<PullPage> {
        let after = cursor(after)?;
        let rows = read_rows(&self.pool, owner, after, i64::from(MAX_PULL) + 1, &[], &[]).await?;
        page(after, rows)
    }
    async fn pull_task(&self, owner: Uuid, after: i64, task: Uuid) -> DomainResult<PullPage> {
        let after = cursor(after)?;
        let mut rows = read_rows(&self.pool, owner, after, 1, &[], &[task]).await?;
        rows.retain(|row| matches!(row.kind.as_str(), "task" | "subtask"));
        page(after, rows)
    }

    async fn push_references(
        &self,
        owner: Uuid,
        after: i64,
        push: Vec<ReferencePush>,
        task: Option<Uuid>,
    ) -> DomainResult<SyncPage> {
        self.write_references(owner, after, push, task).await
    }
}

async fn read_rows<'a>(
    db: impl Executor<'a, Database = Postgres>,
    owner: Uuid,
    after: i64,
    limit: i64,
    excluded: &[Uuid],
    only: &[Uuid],
) -> DomainResult<Vec<Row>> {
    sqlx::query_as::<_, Row>(PULL)
        .bind(owner)
        .bind(after)
        .bind(limit)
        .bind(excluded)
        .bind(only)
        .fetch_all(db)
        .await
        .map_err(|error| DomainError::internal("database.taskies.pull.failed", error))
}

fn page(after: i64, mut rows: Vec<Row>) -> DomainResult<PullPage> {
    let more = rows.len() > MAX_PULL as usize;
    rows.truncate(MAX_PULL as usize);
    let cursor = rows.last().map_or(after, |row| row.seq);
    let records = rows
        .into_iter()
        .map(Row::record)
        .collect::<DomainResult<_>>()?;
    Ok(PullPage {
        cursor,
        records,
        more,
    })
}
