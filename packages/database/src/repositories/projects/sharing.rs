use milestones_core::{
    DomainError, DomainResult, PaginatedResult, PaginationOptions, ProjectGrant, ProjectReader,
    Schedule, SharedProject, SharedTask, VersionedSharedTask,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;
use crate::repositories::projects::PgProjectRepository;
use crate::repositories::projects::row::parse_status;
use crate::repositories::work::{parse_priority, parse_status as task_status};

const SUMMARY_COLUMNS: &str = "SELECT p.id, p.title, p.short_description, p.status,
    to_char(p.start_date, 'YYYY-MM-DD') AS start_date,
    to_char(p.end_date, 'YYYY-MM-DD') AS end_date";
const TASK_COLUMNS: &str =
    "SELECT w.id, w.title, w.status, w.priority, r.revision, g.reader_id AS assignee,
    to_char(w.start_date, 'YYYY-MM-DD') AS start_date,
    to_char(w.due_date, 'YYYY-MM-DD') AS end_date";
const LIVE_SHARES: &str = " FROM project_readers s
    JOIN projects p ON p.owner_id = s.owner_id AND p.id = s.project_id
    JOIN records r ON r.owner_id = p.owner_id AND r.id = p.id AND r.kind = 'project'
    WHERE r.deleted_at IS NULL AND NOT p.archived AND s.reader_id = ";
const LIVE_TASKS: &str = " FROM work_items w
    JOIN records r ON r.owner_id = w.owner_id AND r.id = w.id AND r.kind = w.kind
    LEFT JOIN task_assignees a ON a.owner_id = w.owner_id AND a.project_id = w.project_id AND a.task_id = w.id
    LEFT JOIN project_readers g ON g.owner_id = a.owner_id AND g.project_id = a.project_id
      AND g.reader_id = a.assignee_id AND g.read_tasks
    WHERE w.kind = 'task' AND w.parent_id IS NULL AND r.deleted_at IS NULL AND w.owner_id = ";

fn shared_query(columns: &'static str, reader: Uuid) -> QueryBuilder<Postgres> {
    let mut query = QueryBuilder::new(columns);
    query.push(LIVE_SHARES).push_bind(reader);
    query
}

pub(in crate::repositories) fn shared_writer(actor: Uuid, project: Uuid) -> QueryBuilder<Postgres> {
    let mut query = shared_query("SELECT p.owner_id", actor);
    query
        .push(" AND s.write_tasks AND p.id = ")
        .push_bind(project);
    query
}

pub(in crate::repositories) fn shared_task_reader(
    actor: Uuid,
    project: Uuid,
) -> QueryBuilder<Postgres> {
    let mut query = shared_query("SELECT p.owner_id", actor);
    query
        .push(" AND s.read_tasks AND p.id = ")
        .push_bind(project);
    query
}

fn tasks_query(columns: &'static str, owner: Uuid, project: Uuid) -> QueryBuilder<Postgres> {
    let mut query = QueryBuilder::new(columns);
    query
        .push(LIVE_TASKS)
        .push_bind(owner)
        .push(" AND w.project_id = ")
        .push_bind(project);
    query
}

#[derive(sqlx::FromRow)]
struct SharedProjectRow {
    id: Uuid,
    title: String,
    short_description: String,
    status: String,
    start_date: Option<String>,
    end_date: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SharedTaskRow {
    id: Uuid,
    title: String,
    status: String,
    priority: String,
    revision: i64,
    assignee: Option<Uuid>,
    start_date: Option<String>,
    end_date: Option<String>,
}

fn schedule(start: Option<String>, end: Option<String>) -> DomainResult<Schedule> {
    let date = |input: Option<String>| {
        input
            .map(|value| value.parse())
            .transpose()
            .map_err(|error| DomainError::internal("database.projects.share.date.invalid", error))
    };
    Schedule::new(date(start)?, date(end)?)
        .map_err(|error| DomainError::internal("database.projects.share.date.invalid", error))
}

impl TryFrom<SharedProjectRow> for SharedProject {
    type Error = DomainError;

    fn try_from(row: SharedProjectRow) -> DomainResult<Self> {
        Ok(Self {
            id: row.id,
            title: row.title,
            description: row.short_description,
            status: parse_status(&row.status)?,
            schedule: schedule(row.start_date, row.end_date)?,
        })
    }
}

impl TryFrom<SharedTaskRow> for SharedTask {
    type Error = DomainError;

    fn try_from(row: SharedTaskRow) -> DomainResult<Self> {
        Ok(Self {
            id: row.id,
            title: row.title,
            status: task_status(&row.status)?,
            priority: parse_priority(&row.priority)?,
            assignee: row.assignee,
            schedule: schedule(row.start_date, row.end_date)?,
        })
    }
}

fn failure(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.projects.share.failed", error)
}

fn missing_project(id: Uuid) -> DomainError {
    DomainError::not_found("Project", id.to_string())
}

fn paginated<T>(items: Vec<T>, total: i64) -> DomainResult<PaginatedResult<T>> {
    Ok(PaginatedResult {
        items,
        total: u64::try_from(total).map_err(|error| {
            DomainError::internal("database.projects.share.count.invalid", error)
        })?,
    })
}

impl PgProjectRepository {
    pub(super) async fn share_summary(
        &self,
        reader: Uuid,
        project: Uuid,
    ) -> DomainResult<Option<SharedProject>> {
        shared_query(SUMMARY_COLUMNS, reader)
            .push(" AND p.id = ")
            .push_bind(project)
            .build_query_as::<SharedProjectRow>()
            .fetch_optional(&self.pool)
            .await
            .map_err(failure)?
            .map(SharedProject::try_from)
            .transpose()
    }

    pub(super) async fn list_shares(
        &self,
        reader: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SharedProject>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failure)?;
        let total: i64 = shared_query("SELECT COUNT(*)", reader)
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let rows = shared_query(SUMMARY_COLUMNS, reader)
            .push(" ORDER BY p.id LIMIT ")
            .push_bind(i64::from(page.limit))
            .push(" OFFSET ")
            .push_bind(i64::from(page.offset))
            .build_query_as::<SharedProjectRow>()
            .fetch_all(&mut *tx)
            .await
            .map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        paginated(
            rows.into_iter()
                .map(SharedProject::try_from)
                .collect::<DomainResult<_>>()?,
            total,
        )
    }

    pub(super) async fn shared_tasks(
        &self,
        reader: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<(PaginatedResult<SharedTask>, bool)> {
        // The grant, count, and page must all describe the same database snapshot.
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failure)?;
        let (owner, write_tasks) = shared_query("SELECT p.owner_id, s.write_tasks", reader)
            .push(" AND s.read_tasks AND p.id = ")
            .push_bind(project)
            .build_query_as::<(Uuid, bool)>()
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?
            .ok_or_else(|| missing_project(project))?;
        let total: i64 = tasks_query("SELECT COUNT(*)", owner, project)
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let rows = tasks_query(TASK_COLUMNS, owner, project)
            .push(" ORDER BY w.sort_order, w.id LIMIT ")
            .push_bind(i64::from(page.limit))
            .push(" OFFSET ")
            .push_bind(i64::from(page.offset))
            .build_query_as::<SharedTaskRow>()
            .fetch_all(&mut *tx)
            .await
            .map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        let page = paginated(
            rows.into_iter()
                .map(SharedTask::try_from)
                .collect::<DomainResult<_>>()?,
            total,
        )?;
        Ok((page, write_tasks))
    }

    pub(super) async fn shared_editable_task(
        &self,
        actor: Uuid,
        project: Uuid,
        task: Uuid,
    ) -> DomainResult<VersionedSharedTask> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failure)?;
        let owner: Uuid = shared_writer(actor, project)
            .build_query_scalar()
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?
            .ok_or_else(|| missing_project(project))?;
        let row = tasks_query(TASK_COLUMNS, owner, project)
            .push(" AND w.id = ")
            .push_bind(task)
            .build_query_as::<SharedTaskRow>()
            .fetch_optional(&mut *tx)
            .await
            .map_err(failure)?
            .ok_or_else(|| DomainError::not_found("Task", task.to_string()))?;
        tx.commit().await.map_err(failure)?;
        Ok(VersionedSharedTask {
            revision: row.revision,
            task: row.try_into()?,
        })
    }

    pub(super) async fn project_readers(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectReader>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failure)?;
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM records
             WHERE owner_id = $1 AND id = $2 AND kind = 'project' AND deleted_at IS NULL",
        )
        .bind(owner)
        .bind(project)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failure)?
        .ok_or_else(|| missing_project(project))?;
        let total = sqlx::query_scalar(
            "SELECT COUNT(*) FROM project_readers WHERE owner_id = $1 AND project_id = $2",
        )
        .bind(owner)
        .bind(project)
        .fetch_one(&mut *tx)
        .await
        .map_err(failure)?;
        let rows = sqlx::query_as::<_, (Uuid, bool, bool)>(
            "SELECT reader_id, read_tasks, write_tasks FROM project_readers WHERE owner_id = $1 AND project_id = $2
             ORDER BY reader_id LIMIT $3 OFFSET $4",
        )
        .bind(owner).bind(project).bind(i64::from(page.limit)).bind(i64::from(page.offset))
        .fetch_all(&mut *tx).await.map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        paginated(
            rows.into_iter()
                .map(|(id, read_tasks, write_tasks)| ProjectReader {
                    id,
                    read_tasks,
                    write_tasks,
                })
                .collect(),
            total,
        )
    }

    async fn lock_share(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Transaction<'static, Postgres>> {
        let mut tx = self.pool.begin_write(owner).await.map_err(failure)?;
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM records
             WHERE owner_id = $1 AND id = $2 AND kind = 'project' AND deleted_at IS NULL
             FOR UPDATE",
        )
        .bind(owner)
        .bind(project)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failure)?
        .ok_or_else(|| missing_project(project))?;
        Ok(tx)
    }

    pub(super) async fn grant_reader(
        &self,
        owner: Uuid,
        project: Uuid,
        reader: Uuid,
        grant: ProjectGrant,
    ) -> DomainResult<()> {
        let mut tx = self.lock_share(owner, project).await?;
        // Read archive state after acquiring the same record lock as project writes.
        let available = sqlx::query_scalar::<_, bool>(
            "SELECT NOT archived FROM projects WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(project)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failure)?;
        if available != Some(true) {
            return Err(missing_project(project));
        }

        sqlx::query(
            "INSERT INTO project_readers (owner_id, project_id, reader_id, read_tasks, write_tasks)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (owner_id, project_id, reader_id) DO UPDATE SET
               read_tasks = EXCLUDED.read_tasks OR project_readers.read_tasks,
               write_tasks = EXCLUDED.write_tasks OR project_readers.write_tasks
             WHERE (EXCLUDED.read_tasks AND NOT project_readers.read_tasks)
                OR (EXCLUDED.write_tasks AND NOT project_readers.write_tasks)",
        )
        .bind(owner)
        .bind(project)
        .bind(reader)
        .bind(grant != ProjectGrant::Summary)
        .bind(grant == ProjectGrant::WriteTasks)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            if error
                .as_database_error()
                .is_some_and(|error| error.is_foreign_key_violation())
            {
                DomainError::not_found("Account", reader.to_string())
            } else {
                failure(error)
            }
        })?;
        tx.commit().await.map_err(failure)
    }

    pub(super) async fn revoke_reader(
        &self,
        owner: Uuid,
        project: Uuid,
        reader: Uuid,
    ) -> DomainResult<()> {
        let mut tx = self.lock_share(owner, project).await?;
        sqlx::query(
            "DELETE FROM project_readers WHERE owner_id = $1 AND project_id = $2 AND reader_id = $3",
        )
        .bind(owner)
        .bind(project)
        .bind(reader)
        .execute(&mut *tx)
        .await
        .map_err(failure)?;
        tx.commit().await.map_err(failure)
    }
}
