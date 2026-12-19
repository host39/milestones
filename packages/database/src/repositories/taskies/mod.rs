use async_trait::async_trait;
use milestones_core::domains::taskies::{
    Fields, Kind, MAX_PULL, PullPage, PullRecord, PullRepository, cursor,
};
use milestones_core::{AppLink, AppLinks, DomainError, DomainResult, Priority};
use sqlx::PgPool;
use sqlx::types::Json;
use uuid::Uuid;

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
                Kind::Project => Fields::Project { title },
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

#[async_trait]
impl PullRepository for PgTaskiesPull {
    async fn pull(&self, owner: Uuid, after: i64) -> DomainResult<PullPage> {
        let after = cursor(after)?;
        let mut rows = sqlx::query_as::<_, Row>(PULL)
            .bind(owner)
            .bind(after)
            .bind(i64::from(MAX_PULL) + 1)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| DomainError::internal("database.taskies.pull.failed", error))?;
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
}
