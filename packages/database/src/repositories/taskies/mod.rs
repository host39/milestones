use async_trait::async_trait;
use milestones_core::domains::taskies::{
    Accepted, Fields, Kind, LinkedTask, MAX_PULL, PairedLabel, PairedTaskCreate, PullPage,
    PullRecord, RecurrenceSummary, ReferencePush, SyncPage, TaskiesDetails, TaskiesRepository,
    TimeEntry, TimeImport, cursor,
};
use milestones_core::{
    AppLink, AppLinks, DomainError, DomainResult, PaginatedResult, PaginationOptions, Priority,
};
use sqlx::types::Json;
use sqlx::{Executor, PgPool, Postgres};
use uuid::Uuid;

use crate::repositories::{PgWorkRepository, owner::OwnerWrite};

mod labels;
mod push;
mod time;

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
    label_project_id: Option<Uuid>,
    label_links: Json<Vec<[String; 3]>>,
    links: Json<Vec<[String; 3]>>,
}

#[derive(sqlx::FromRow)]
struct LinkedRow {
    task: Uuid,
    parent: Option<Uuid>,
    title: String,
    revision: i64,
    server: String,
    remote: String,
    accepted_at: Option<i64>,
}

const LINKED: &str = "SELECT w.id AS task, w.parent_id AS parent, w.title, r.revision, l.server,
         l.remote_id AS remote, l.taskies_sync_at AS accepted_at
     FROM work_links l
     JOIN work_items w ON w.owner_id = l.owner_id AND w.id = l.work_id
     JOIN records r ON r.owner_id = w.owner_id AND r.id = w.id AND r.kind = w.kind
     WHERE l.owner_id = $1 AND l.project_id = $2 AND l.app = 'taskies' AND r.deleted_at IS NULL
     ORDER BY w.id, l.position LIMIT $3 OFFSET $4";

const LINKED_COUNT: &str = "SELECT count(*) FROM work_links l
     JOIN records r ON r.owner_id = l.owner_id AND r.id = l.work_id AND r.kind = l.kind
     WHERE l.owner_id = $1 AND l.project_id = $2 AND l.app = 'taskies' AND r.deleted_at IS NULL";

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
                Kind::Label => Fields::Label {
                    name: title,
                    project: self.label_project_id,
                    links: crate::repositories::labels::row::decode_label_links(
                        self.label_links.0,
                    )?,
                },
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
impl TaskiesDetails for PgTaskiesPull {
    async fn linked(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LinkedTask>> {
        let failed = |_| {
            DomainError::internal(
                "database.taskies.linked.failed",
                "Taskies link storage unavailable",
            )
        };
        let (total, rows) = tokio::try_join!(
            sqlx::query_scalar::<_, i64>(LINKED_COUNT)
                .bind(owner)
                .bind(project)
                .fetch_one(&self.pool),
            sqlx::query_as::<_, LinkedRow>(LINKED)
                .bind(owner)
                .bind(project)
                .bind(i64::from(page.limit))
                .bind(i64::from(page.offset))
                .fetch_all(&self.pool),
        )
        .map_err(failed)?;
        let items = rows.into_iter().map(|row| {
            let accepted_at = row.accepted_at.map(jiff::Timestamp::from_microsecond);
            Ok(LinkedTask {
                task: row.task,
                parent: row.parent,
                title: row.title,
                revision: row.revision,
                server: row.server,
                remote: row.remote,
                accepted_at: accepted_at.transpose().map_err(|error| {
                    DomainError::internal("database.taskies.last_change.invalid", error)
                })?,
            })
        });
        Ok(PaginatedResult {
            items: items.collect::<DomainResult<_>>()?,
            total: u64::try_from(total).map_err(|error| {
                DomainError::internal("database.taskies.linked.count.invalid", error)
            })?,
        })
    }

    async fn time_links(
        &self,
        owner: Uuid,
        task: Uuid,
    ) -> DomainResult<Vec<(String, String, i32)>> {
        self.read_time_links(owner, task).await
    }

    async fn time_entries(
        &self,
        owner: Uuid,
        task: Uuid,
        reference: &AppLink,
    ) -> DomainResult<Vec<TimeEntry>> {
        self.read_time_entries(owner, task, reference).await
    }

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
}

#[async_trait]
impl TaskiesRepository for PgTaskiesPull {
    async fn pull_labels(&self, owner: Uuid, after: i64, project: Uuid) -> DomainResult<PullPage> {
        let after = cursor(after)?;
        let rows = sqlx::query_as::<_, Row>(PULL)
            .bind(owner)
            .bind(after)
            .bind(i64::from(MAX_PULL) + 1)
            .bind(&[] as &[Uuid])
            .bind(&[] as &[Uuid])
            .bind(project)
            .bind(true)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| DomainError::internal("database.taskies.labels.failed", error))?;
        page(after, rows)
    }

    async fn pair_label(&self, owner: Uuid, edit: PairedLabel) -> DomainResult<Accepted> {
        self.write_paired_label(owner, edit).await
    }

    async fn import_time(&self, owner: Uuid, input: TimeImport) -> DomainResult<Accepted> {
        self.write_time_entries(owner, input).await
    }

    async fn paired_deletion_state(
        &self,
        owner: Uuid,
        task: Uuid,
        reference: &AppLink,
    ) -> DomainResult<PullPage> {
        let eligible: Option<i64> = sqlx::query_scalar(
            "SELECT c.seq FROM records r
             JOIN record_changes c USING (owner_id, id, kind)
             JOIN work_items w USING (owner_id, id, kind)
             JOIN work_links l ON l.owner_id = r.owner_id AND l.work_id = r.id AND l.kind = r.kind
             JOIN records project ON project.owner_id = r.owner_id AND project.id = w.project_id
                AND project.kind = 'project' AND project.deleted_at IS NULL
             JOIN projects p ON p.owner_id = project.owner_id AND p.id = project.id
             WHERE r.owner_id = $1 AND r.id = $2 AND l.app = 'taskies' AND l.server = $3 AND l.remote_id = $4
               AND NOT p.archived
               AND NOT EXISTS (
                   SELECT 1 FROM work_links habit
                   WHERE habit.owner_id = r.owner_id AND habit.work_id = r.id AND habit.app = 'habits'
               )
               AND (w.parent_id IS NULL OR EXISTS (
                   SELECT 1 FROM records parent WHERE parent.owner_id = r.owner_id
                     AND parent.id = w.parent_id AND parent.kind = 'task' AND parent.deleted_at IS NULL
               ))
               AND NOT EXISTS (
                   SELECT 1 FROM work_items child JOIN records rc USING (owner_id, id, kind)
                   WHERE child.owner_id = r.owner_id AND child.parent_id = r.id
                     AND (rc.deleted_at IS NULL OR rc.deleted_at >= r.deleted_at)
               )",
        )
        .bind(owner).bind(task).bind(reference.server()).bind(reference.id())
        .fetch_optional(&self.pool).await
        .map_err(|_| DomainError::internal("database.taskies.deletion_state.failed", "Deletion proof unavailable"))?;
        if let Some(seq) = eligible {
            let page = self.pull_task(owner, 0, task).await?;
            // Return proof only when the projected record is still the exact one checked above.
            if page
                .records
                .first()
                .is_some_and(|record| record.sequence == seq)
            {
                return Ok(page);
            }
        }
        Ok(PullPage {
            cursor: 0,
            records: vec![],
            more: false,
        })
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
        let rows = read_rows(
            &self.pool,
            owner,
            after,
            i64::from(MAX_PULL) + 1,
            &[],
            &[],
            None,
        )
        .await?;
        page(after, rows)
    }
    async fn pull_task(&self, owner: Uuid, after: i64, task: Uuid) -> DomainResult<PullPage> {
        let after = cursor(after)?;
        let mut rows = read_rows(&self.pool, owner, after, 1, &[], &[task], None).await?;
        rows.retain(|row| matches!(row.kind.as_str(), "task" | "subtask"));
        page(after, rows)
    }

    async fn pull_project(
        &self,
        owner: Uuid,
        after: i64,
        project: Uuid,
        task: Option<Uuid>,
    ) -> DomainResult<PullPage> {
        let after = cursor(after)?;
        let active = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                SELECT 1 FROM records r JOIN projects p USING (owner_id, id)
                WHERE r.owner_id = $1 AND r.id = $2 AND r.kind = 'project'
                  AND r.deleted_at IS NULL AND NOT p.archived
            )",
        )
        .bind(owner)
        .bind(project)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| {
            DomainError::internal(
                "database.taskies.project.failed",
                "Project preview unavailable",
            )
        })?;
        if !active {
            return Err(DomainError::not_found(
                "Active Milestones project",
                project.to_string(),
            ));
        }
        let ids = task.as_slice();
        let limit = if task.is_some() {
            1
        } else {
            i64::from(MAX_PULL) + 1
        };
        let mut rows = read_rows(&self.pool, owner, after, limit, &[], ids, Some(project)).await?;
        if task.is_some() {
            rows.retain(|row| matches!(row.kind.as_str(), "task" | "subtask"));
        }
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
    project: Option<Uuid>,
) -> DomainResult<Vec<Row>> {
    sqlx::query_as::<_, Row>(PULL)
        .bind(owner)
        .bind(after)
        .bind(limit)
        .bind(excluded)
        .bind(only)
        .bind(project)
        .bind(false)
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
