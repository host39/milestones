//! Every mutation locks the live project, then the parent task (for a subtask),
//! then the target. Hold these locks through the parent revision/status update.
//! No mutation loads siblings.

mod assignees;
mod comments;
mod create_peer;
mod links;
mod recurrence;
mod relocate;
mod row;
mod sql;
mod time;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::taskies::PlanningEdit;
use milestones_core::{
    Activity, ActivitySource, AppLink, AppLinks, CommentScope, DomainError, DomainResult, Edit,
    LinkChange, PaginatedResult, PaginationOptions, PlanningScope, Progress, Record, TaskBatch,
    TaskComment, TaskFilter, TaskStatus, WorkHeader, WorkParent, WorkRepository, WorkScope,
    title_key,
};
use sqlx::{PgPool, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::activity::{ActivityReader, CASCADE, activity_error};
use crate::repositories::attachments::AttachmentCascade;
use crate::repositories::dependencies::DependencyCascade;
use crate::repositories::labels::LabelCascade;
use crate::repositories::notifications::Notice;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::read::snapshot;
use crate::repositories::record::{HeaderRow, stale, validate_create, validate_save};
use crate::repositories::search::SearchWriter;
use crate::repositories::undo::check_creation;
use crate::repositories::work::row::{PlanningRow, ProjectProgress, Totals};
pub(crate) use crate::repositories::work::row::{
    WorkRow, parse_priority, parse_status, priority, status,
};
pub(crate) use crate::repositories::work::sql::assignees;
use crate::repositories::{PgViewRepository, projects};

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.work.write.failed", error)
    }
}

fn missing(parent: WorkParent) -> DomainError {
    DomainError::not_found("Parent", parent.id().to_string())
}

fn kind(parent: WorkParent) -> &'static str {
    match parent {
        WorkParent::Project(_) => "task",
        WorkParent::Task { .. } => "subtask",
    }
}

fn notice(parent: WorkParent, edit: Edit, item: &WorkHeader) -> Notice {
    Notice {
        actor: edit.actor,
        owner: edit.owner,
        project: parent.project_id(),
        work: item.id(),
        at: edit.at,
    }
}

macro_rules! scope {
    ($query:expr, $owner:expr, $parent:ident) => {
        $query
            .bind($owner)
            .bind($parent.project_id())
            .bind($parent.task_id())
    };
}

macro_rules! bind_item {
    ($query:expr, $parent:ident, $item:ident) => {{
        let fields = $item.fields();
        let details = &fields.details;
        scope!($query, $item.record().owner(), $parent)
            .bind($item.id())
            .bind(kind($parent))
            .bind(&fields.title)
            .bind(&details.description)
            .bind(status($item.status()))
            .bind(priority(details.priority))
            .bind(details.estimate.map(|estimate| estimate.points()))
            .bind(details.tracked_minutes.map(i64::from))
            .bind(i64::from(fields.order))
            .bind(details.schedule.start().map(|date| date.to_string()))
            .bind(details.schedule.end().map(|date| date.to_string()))
    }};
}

#[derive(Clone, Debug)]
pub struct PgWorkRepository {
    pool: PgPool,
}

pub(in crate::repositories) enum PeerEdit {
    Status(TaskStatus),
    Title(String),
    Notes(String),
    Planning(PlanningEdit),
    Delete,
}

impl PgWorkRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    fn planning_query(
        select: &'static str,
        account: Uuid,
        scope: PlanningScope<'_>,
    ) -> QueryBuilder<Postgres> {
        let mut query = QueryBuilder::new(select);
        query.push(sql::PLANNING_SCOPE);
        if let PlanningScope::OwnOpen(projects) = scope {
            query
                .push(sql::PLANNING_OWNED)
                .push_bind(account)
                .push(" AND p.id = ANY(")
                .push_bind(projects)
                .push(")");
        } else {
            query
                .push(sql::PLANNING_ACCESS)
                .push_bind(account)
                .push(")");
        }
        query.push(" AND NOT p.archived");
        let PlanningScope::Selected { projects, goals } = scope else {
            query.push(sql::OPEN_TASKS);
            if matches!(scope, PlanningScope::Assigned) {
                query
                    .push(sql::PLANNING_ASSIGNED)
                    .push_bind(account)
                    .push(")");
            }
            return query;
        };
        query.push(" AND (FALSE");
        if !projects.is_empty() {
            query.push(" OR p.id IN (");
            let mut ids = query.separated(", ");
            for &id in projects {
                ids.push_bind(id);
            }
            ids.push_unseparated(")");
        }
        if !goals.is_empty() {
            query.push(" OR (p.goal_id IN (");
            let mut ids = query.separated(", ");
            for &id in goals {
                ids.push_bind(id);
            }
            ids.push_unseparated(")");
            query.push(sql::PLANNING_GOAL);
        }
        query.push(")");
        query
    }

    async fn begin(
        &self,
        owner: Uuid,
        parent: WorkParent,
    ) -> DomainResult<(Transaction<'static, Postgres>, HeaderRow)> {
        let mut tx = self.pool.begin_write(owner).await?;
        let row = Self::lock_parent(&mut tx, owner, parent).await?;
        Ok((tx, row))
    }

    async fn lock_parent(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        parent: WorkParent,
    ) -> DomainResult<HeaderRow> {
        let project = sqlx::query_as::<_, HeaderRow>(Self::PROJECT)
            .bind(owner)
            .bind(parent.project_id())
            .fetch_optional(&mut **tx)
            .await
            .map_err(write_error)?
            .ok_or_else(|| missing(parent))?;
        match parent {
            WorkParent::Project(_) => Ok(project),
            WorkParent::Task { .. } => {
                scope!(sqlx::query_as::<_, HeaderRow>(Self::TASK), owner, parent)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| missing(parent))
            }
        }
    }

    async fn require_live_top_level_task(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        project: Uuid,
        task: Uuid,
        allow_archived: bool,
    ) -> DomainResult<()> {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT w.id FROM work_items w
             JOIN records r ON r.owner_id = w.owner_id AND r.id = w.id AND r.kind = w.kind
             JOIN projects p ON p.owner_id = w.owner_id AND p.id = w.project_id
             JOIN records pr ON pr.owner_id = p.owner_id AND pr.id = p.id AND pr.kind = p.kind
             WHERE w.owner_id = $1 AND w.project_id = $2 AND w.id = $3
               AND w.kind = 'task' AND w.parent_id IS NULL AND r.deleted_at IS NULL
               AND pr.deleted_at IS NULL AND ($4 OR NOT p.archived)",
        )
        .bind(owner)
        .bind(project)
        .bind(task)
        .bind(allow_archived)
        .fetch_optional(&mut **tx)
        .await
        .map_err(write_error)?
        .ok_or_else(|| DomainError::not_found("Task", task.to_string()))?;
        Ok(())
    }

    async fn advance_owner_cursor(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
    ) -> DomainResult<()> {
        // Invalidate replacement previews for changes stored outside planning records.
        sqlx::query(
            "INSERT INTO owner_changes (owner_id, revision) VALUES ($1, 1)
             ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1",
        )
        .bind(owner)
        .execute(&mut **tx)
        .await
        .map_err(write_error)?;
        Ok(())
    }

    async fn insert_created(
        tx: &mut Transaction<'_, Postgres>,
        parent: WorkParent,
        parent_edit: Edit,
        item: &WorkHeader,
        next: Record,
        source: Option<ActivitySource>,
    ) -> DomainResult<()> {
        let owner = parent_edit.owner;
        sqlx::query(sql::INSERT_RECORD)
            .bind(item.id())
            .bind(owner)
            .bind(kind(parent))
            .bind(parent_edit.at.as_microsecond())
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        bind_item!(sqlx::query(Self::INSERT), parent, item)
            .bind(title_key(&item.fields().title))
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        sqlx::query(sql::CREATED)
            .bind(owner)
            .bind(item.id())
            .bind(kind(parent))
            .bind(parent_edit.at.as_microsecond())
            .bind(source.map(ActivitySource::as_str))
            .bind(source.is_some())
            .bind(parent_edit.actor)
            .execute(&mut **tx)
            .await
            .map_err(activity_error)?;
        Self::advance(tx, parent, next, parent_edit.actor, source).await?;
        tx.index_work(parent, item).await?;
        notice(parent, parent_edit, item)
            .mention(tx, &item.fields().details.description, "")
            .await?;
        Ok(())
    }

    pub(in crate::repositories) async fn apply_peer_edit(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        scope: WorkScope,
        link: &AppLink,
        change: PeerEdit,
    ) -> DomainResult<()> {
        let parent = scope.parent;
        let parent_row = Self::lock_parent(tx, owner, parent).await?;
        let parent_record = parent_row.record()?;
        let archived = sqlx::query_scalar::<_, bool>(
            "SELECT archived FROM projects WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(parent.project_id())
        .fetch_one(&mut **tx)
        .await
        .map_err(write_error)?;
        if archived {
            return Err(DomainError::business_rule(
                "Archived projects do not accept Taskies changes.",
                "PROJECT_ARCHIVED",
            ));
        }
        let row = scope!(sqlx::query_as::<_, WorkRow>(Self::GET), owner, parent)
            .bind(scope.item_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(write_error)?
            .ok_or_else(|| DomainError::not_found("Work item", scope.item_id.to_string()))?;
        let mut item = WorkHeader::try_from(row)?;
        let clock = Timestamp::from_microsecond(Timestamp::now().as_microsecond())
            .map_err(|error| DomainError::internal("database.work.clock.invalid", error))?;
        let edit = Edit {
            owner,
            actor: owner,
            id: scope.item_id,
            expected_revision: item.record().revision(),
            at: clock
                .max(item.record().updated_at())
                .max(parent_record.updated_at()),
        };
        let mut fields = item.fields().clone();
        let mut status = item.status();
        let deleting = matches!(change, PeerEdit::Delete);
        if matches!(change, PeerEdit::Status(_) | PeerEdit::Delete) {
            Self::require_taskies_leaf(tx, owner, scope.item_id, deleting).await?;
        }
        match change {
            PeerEdit::Title(title) => fields.title = title,
            PeerEdit::Notes(notes) => fields.details.description = notes,
            PeerEdit::Status(next) => status = next,
            PeerEdit::Planning(PlanningEdit::Schedule(schedule)) => {
                fields.details.schedule = schedule
            }
            PeerEdit::Planning(PlanningEdit::Priority(priority)) => {
                fields.details.priority = priority
            }
            PeerEdit::Delete => item.delete(edit)?,
        }
        if !deleting {
            item.update(edit, fields, status)?;
        }
        validate_save(edit, item.record(), "work item")?;
        Self::save_locked(
            tx,
            parent,
            &parent_row,
            edit,
            &item,
            Some(ActivitySource::Taskies),
        )
        .await?;
        if !item.record().is_deleted() {
            Self::mark_taskies_change(tx, owner, scope.item_id, link).await?;
        }
        Ok(())
    }

    async fn require_taskies_leaf(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        task: Uuid,
        deleting: bool,
    ) -> DomainResult<()> {
        let has_children: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM work_items w JOIN records r USING (owner_id, id, kind)
                WHERE r.owner_id = $1 AND w.parent_id = $2 AND r.deleted_at IS NULL
            )",
        )
        .bind(owner)
        .bind(task)
        .fetch_one(&mut **tx)
        .await
        .map_err(write_error)?;
        if has_children {
            return Err(if deleting {
                DomainError::business_rule(
                    "Only a linked leaf task can be deleted by Taskies.",
                    "PAIRED_DELETE_UNAVAILABLE",
                )
            } else {
                DomainError::business_rule(
                    "Only a linked leaf task can receive a Taskies completion.",
                    "PAIRED_COMPLETION_UNAVAILABLE",
                )
            });
        }
        Ok(())
    }

    async fn save_locked(
        tx: &mut Transaction<'_, Postgres>,
        parent: WorkParent,
        parent_row: &HeaderRow,
        edit: Edit,
        item: &WorkHeader,
        source: Option<ActivitySource>,
    ) -> DomainResult<()> {
        let record = item.record();
        let previous = scope!(
            sqlx::query_scalar::<_, String>(Self::PREVIOUS),
            edit.owner,
            parent
        )
        .bind(edit.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(write_error)?
        .ok_or_else(|| DomainError::not_found("Work item", edit.id.to_string()))?;
        let description = &item.fields().details.description;
        if !record.is_deleted() && description.contains('@') {
            let previous = sqlx::query_scalar::<_, String>(
                "SELECT description FROM work_items WHERE owner_id = $1 AND id = $2",
            )
            .bind(edit.owner)
            .bind(edit.id)
            .fetch_one(&mut **tx)
            .await
            .map_err(write_error)?;
            notice(parent, edit, item)
                .mention(tx, description, &previous)
                .await?;
        }
        Self::write_item(tx, parent, edit, item, source).await?;
        if record.is_deleted() || parse_status(&previous)?.changes_progress(item.status()) {
            let next = parent.advance(parent_row.record()?, edit)?;
            Self::advance(tx, parent, next, edit.actor, source).await?;
        }
        tx.index_work(parent, item).await?;
        Ok(())
    }

    pub(crate) async fn move_status(
        tx: &mut Transaction<'_, Postgres>,
        project: &Record,
        edit: Edit,
        task: &Record,
        previous: TaskStatus,
        next: TaskStatus,
    ) -> DomainResult<()> {
        let changed = sqlx::query(sql::SAVE_RECORD)
            .bind(edit.at.as_microsecond())
            .bind(None::<i64>)
            .bind(edit.owner)
            .bind(edit.id)
            .bind("task")
            .bind(edit.expected_revision)
            .bind(task.created_at().as_microsecond())
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        if changed.rows_affected() != 1 {
            return Err(stale());
        }
        let changed = sqlx::query(sql::MOVE_STATUS)
            .bind(status(next))
            .bind(edit.owner)
            .bind(project.id())
            .bind(task.id())
            .bind(status(previous))
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        if changed.rows_affected() != 1 {
            return Err(stale());
        }
        sqlx::query(sql::LANE_ACTIVITY)
            .bind(edit.owner)
            .bind(edit.id)
            .bind(edit.expected_revision + 1)
            .bind(edit.at.as_microsecond())
            .bind(edit.actor)
            .execute(&mut **tx)
            .await
            .map_err(activity_error)?;
        if previous.changes_progress(next) {
            let parent = WorkParent::Project(project.id());
            Self::advance(
                tx,
                parent,
                parent.advance(*project, edit)?,
                edit.actor,
                None,
            )
            .await?;
        }
        Ok(())
    }

    async fn advance(
        tx: &mut Transaction<'_, Postgres>,
        parent: WorkParent,
        next: Record,
        actor: Uuid,
        source: Option<ActivitySource>,
    ) -> DomainResult<()> {
        let changed = sqlx::query(sql::ADVANCE)
            .bind(next.updated_at().as_microsecond())
            .bind(next.owner())
            .bind(next.id())
            .bind(next.revision() - 1)
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        if changed.rows_affected() != 1 {
            return Err(stale());
        }
        let (record_kind, status_changed) = if let WorkParent::Project(id) = parent {
            let progress = scope!(
                sqlx::query_as::<_, ProjectProgress>(sql::PROJECT_PROGRESS),
                next.owner(),
                parent
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(write_error)?;
            let current = projects::parse_status(&progress.status)?;
            let derived = current.after_progress(Progress::try_from(progress.totals)?);
            if current != derived {
                sqlx::query(sql::SET_STATUS)
                    .bind(projects::status(derived))
                    .bind(next.owner())
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
            }
            ("project", current != derived)
        } else {
            ("task", false)
        };
        sqlx::query(sql::PROGRESS_ACTIVITY)
            .bind(next.owner())
            .bind(next.id())
            .bind(record_kind)
            .bind(actor)
            .bind(next.revision())
            .bind(next.updated_at().as_microsecond())
            .bind(status_changed)
            .bind(source.map(ActivitySource::as_str))
            .execute(&mut **tx)
            .await
            .map_err(activity_error)?;
        Ok(())
    }

    async fn write_item(
        tx: &mut Transaction<'_, Postgres>,
        parent: WorkParent,
        edit: Edit,
        item: &WorkHeader,
        source: Option<ActivitySource>,
    ) -> DomainResult<()> {
        let record = item.record();
        let changed = sqlx::query(sql::SAVE_RECORD)
            .bind(edit.at.as_microsecond())
            .bind(record.deleted_at().map(|at| at.as_microsecond()))
            .bind(edit.owner)
            .bind(edit.id)
            .bind(kind(parent))
            .bind(edit.expected_revision)
            .bind(record.created_at().as_microsecond())
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        if changed.rows_affected() != 1 {
            return Err(stale());
        }
        if record.is_deleted() {
            sqlx::query(sql::DELETED)
                .bind(edit.owner)
                .bind(edit.id)
                .bind(kind(parent))
                .bind(record.revision())
                .bind(edit.at.as_microsecond())
                .bind(source.map(ActivitySource::as_str))
                .bind(edit.actor)
                .execute(&mut **tx)
                .await
                .map_err(activity_error)?;
            if let WorkParent::Project(project_id) = parent {
                Self::cascade(tx, project_id, edit).await?;
                sqlx::query("DELETE FROM view_task_order WHERE owner_id = $1 AND project_id = $2 AND task_id = $3")
                    .bind(edit.owner).bind(project_id).bind(edit.id).execute(&mut **tx).await.map_err(write_error)?;
            }
            tx.delete_attachments(edit, parent.project_id(), Some(edit.id))
                .await?;
            tx.delete_work_labels(edit, parent.project_id()).await?;
            tx.delete_dependencies(edit, parent.project_id()).await?;
        } else {
            let entry = bind_item!(sqlx::query(Self::CHANGED), parent, item)
                .bind(record.revision())
                .bind(edit.at.as_microsecond())
                .bind(source.map(ActivitySource::as_str))
                .bind(edit.actor)
                .execute(&mut **tx)
                .await
                .map_err(activity_error)?;
            if entry.rows_affected() != 1 {
                return Err(stale());
            }
            let fields = bind_item!(sqlx::query(Self::UPDATE), parent, item)
                .bind(title_key(&item.fields().title))
                .execute(&mut **tx)
                .await
                .map_err(write_error)?;
            if fields.rows_affected() != 1 {
                return Err(stale());
            }
        }
        Ok(())
    }

    async fn cascade(
        tx: &mut Transaction<'_, Postgres>,
        project_id: Uuid,
        edit: Edit,
    ) -> DomainResult<()> {
        let parent = WorkParent::Task {
            project_id,
            task_id: edit.id,
        };
        let live = scope!(
            sqlx::query_scalar::<_, i64>(sql::LIVE_LEAVES),
            edit.owner,
            parent
        )
        .fetch_one(&mut **tx)
        .await
        .map_err(write_error)?;
        scope!(sqlx::query(CASCADE), edit.owner, parent)
            .bind(edit.at.as_microsecond())
            .bind(edit.actor)
            .execute(&mut **tx)
            .await
            .map_err(activity_error)?;
        let deleted = scope!(sqlx::query(sql::DELETE_LEAVES), edit.owner, parent)
            .bind(edit.at.as_microsecond())
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        // Roll back everything on a newer child clock or exhausted revision.
        if u64::try_from(live).ok() != Some(deleted.rows_affected()) {
            return Err(stale());
        }
        Ok(())
    }
}

#[async_trait]
impl WorkRepository for PgWorkRepository {
    async fn create(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        item: &WorkHeader,
    ) -> DomainResult<()> {
        let owner = parent_edit.owner;
        validate_create(owner, item.record(), "work item")?;
        if parent_edit.id != parent.id() {
            return Err(stale());
        }
        if item.record().created_at() != parent_edit.at {
            return Err(DomainError::validation(
                "New work must start at the parent edit time.",
            ));
        }
        if matches!(parent, WorkParent::Task { .. }) && item.status() != TaskStatus::Todo {
            return Err(DomainError::validation("New subtasks must start in Todo."));
        }
        let (mut tx, row) = self.begin(owner, parent).await?;
        let next = parent.advance(row.record()?, parent_edit)?;
        Self::insert_created(&mut tx, parent, parent_edit, item, next, None).await?;
        tx.commit().await.map_err(write_error)
    }

    async fn get(
        &self,
        owner: Uuid,
        parent: WorkParent,
        id: Uuid,
    ) -> DomainResult<Option<WorkHeader>> {
        let row = scope!(sqlx::query_as::<_, WorkRow>(Self::GET), owner, parent)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| DomainError::internal("database.work.get.failed", err))?;
        row.map(WorkHeader::try_from).transpose()
    }

    async fn lookup(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<(WorkParent, WorkHeader)>> {
        let mut query = QueryBuilder::new(Self::PLANNING_COLUMNS);
        query
            .push(sql::PLANNING_SCOPE)
            .push(sql::PLANNING_OWNED)
            .push_bind(owner)
            .push(" AND w.id = ")
            .push_bind(id);
        let row = query
            .build_query_as::<PlanningRow>()
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| DomainError::internal("database.work.lookup.failed", error))?;
        row.map(PlanningRow::work).transpose()
    }

    async fn links(&self, owner: Uuid, scope: WorkScope) -> DomainResult<(i64, AppLinks)> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(links::failed)?;
        let record = Self::link_target(&mut tx, owner, scope, sql::LINK_TARGET).await?;
        let links = Self::load_links(&mut tx, owner, scope.item_id).await?;
        tx.commit().await.map_err(links::failed)?;
        Ok((record.revision(), links))
    }

    async fn change_link(
        &self,
        parent: WorkParent,
        edit: Edit,
        change: LinkChange,
    ) -> DomainResult<i64> {
        let (mut tx, _) = self.begin(edit.owner, parent).await?;
        let scope = WorkScope {
            parent,
            item_id: edit.id,
        };
        let record = Self::link_target(&mut tx, edit.owner, scope, Self::LOCK_LINK_TARGET).await?;
        let links = Self::load_links(&mut tx, edit.owner, edit.id).await?;
        let revision =
            Self::apply_reference(&mut tx, scope, record, links, edit, change, None).await?;
        tx.commit().await.map_err(links::failed)?;
        Ok(revision)
    }

    async fn activity(
        &self,
        owner: Uuid,
        scope: WorkScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.pool
            .history(
                owner,
                scope.item_id,
                kind(scope.parent),
                Some(scope.parent),
                page,
            )
            .await
    }

    async fn list(
        &self,
        owner: Uuid,
        parent: WorkParent,
        filter: TaskFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>> {
        let failed = |err| DomainError::internal("database.work.list.failed", err);
        // Parent visibility, field types and filtered totals must describe the same page.
        snapshot(&self.pool, async move |mut tx| {
            if !scope!(sqlx::query_scalar::<_, bool>(sql::PARENT), owner, parent)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?
            {
                return Err(missing(parent));
            }
            let filter =
                PgViewRepository::resolve_filter(&mut tx, owner, parent.project_id(), filter)
                    .await?;
            let cache = filter.is_empty();
            let siblings = |select: &'static str| {
                let mut query = QueryBuilder::<Postgres>::new(select);
                query
                    .push(
                        " FROM work_items w JOIN records r USING (owner_id, id, kind)
                WHERE r.deleted_at IS NULL AND w.owner_id = ",
                    )
                    .push_bind(owner)
                    .push(" AND w.project_id = ")
                    .push_bind(parent.project_id())
                    .push(" AND w.parent_id IS NOT DISTINCT FROM ")
                    .push_bind(parent.task_id());
                PgViewRepository::apply_filter(&mut query, &filter);
                query
            };
            let total = siblings("SELECT COUNT(*)")
                .build_query_scalar::<i64>()
                .persistent(cache)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?;
            let rows = siblings(Self::PLANNING_COLUMNS)
                .push(" ORDER BY w.sort_order, w.id LIMIT ")
                .push_bind(i64::from(page.limit))
                .push(" OFFSET ")
                .push_bind(i64::from(page.offset))
                .build_query_as::<WorkRow>()
                .persistent(cache)
                .fetch_all(&mut *tx)
                .await
                .map_err(failed)?;
            tx.commit().await.map_err(failed)?;
            Ok(PaginatedResult {
                items: rows
                    .into_iter()
                    .map(WorkHeader::try_from)
                    .collect::<DomainResult<_>>()?,
                total: u64::try_from(total)
                    .map_err(|err| DomainError::internal("database.work.count.invalid", err))?,
            })
        })
        .await
    }

    async fn planning_tasks(
        &self,
        account: Uuid,
        scope: PlanningScope<'_>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>> {
        let error = |err| DomainError::internal("database.work.planning.failed", err);
        snapshot(&self.pool, async move |mut tx| {
            let total: i64 = Self::planning_query("SELECT COUNT(*)", account, scope)
                .build_query_scalar()
                .fetch_one(&mut *tx)
                .await
                .map_err(error)?;
            let order = match scope {
                PlanningScope::Open | PlanningScope::Assigned | PlanningScope::OwnOpen(_) => {
                    sql::OPEN_ORDER
                }
                PlanningScope::Selected { .. } => sql::PLANNING_ORDER,
            };
            let rows = Self::planning_query(Self::PLANNING_COLUMNS, account, scope)
                .push(order)
                .push_bind(i64::from(page.limit))
                .push(" OFFSET ")
                .push_bind(i64::from(page.offset))
                .build_query_as::<PlanningRow>()
                .fetch_all(&mut *tx)
                .await
                .map_err(error)?;
            tx.commit().await.map_err(error)?;

            let items = rows
                .into_iter()
                .map(PlanningRow::work)
                .collect::<DomainResult<_>>()?;
            let total = u64::try_from(total)
                .map_err(|err| DomainError::internal("database.work.count.invalid", err))?;
            Ok(PaginatedResult { items, total })
        })
        .await
    }

    async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress> {
        let row = scope!(sqlx::query_as::<_, Totals>(sql::TOTALS), owner, parent)
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| DomainError::internal("database.work.progress.failed", err))?
            .ok_or_else(|| missing(parent))?;
        Progress::try_from(row)
    }

    async fn patch_tasks(
        &self,
        project_id: Uuid,
        batch: TaskBatch,
    ) -> DomainResult<Vec<WorkHeader>> {
        let parent = WorkParent::Project(project_id);
        let owner = batch.owner();
        let (mut tx, row) = self.begin(owner, parent).await?;
        let project = row.record()?;
        // A concurrent archive can commit while the project lock is pending.
        let archived = sqlx::query_scalar::<_, bool>(
            "SELECT archived FROM projects WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(write_error)?;
        batch.require_project(project, archived)?;

        let sql = Self::batch_query(batch.edits().len());
        let mut query = scope!(
            sqlx::query_as::<_, WorkRow>(sqlx::AssertSqlSafe(sql)),
            owner,
            parent
        );
        for edit in batch.edits() {
            query = query.bind(edit.id);
        }
        let rows = query.fetch_all(&mut *tx).await.map_err(write_error)?;
        if rows.len() != batch.edits().len() {
            return Err(DomainError::not_found("Task", "selection"));
        }

        let mut progress = None;
        let mut items = Vec::with_capacity(rows.len());
        for (&edit, row) in batch.edits().iter().zip(rows) {
            let mut item = WorkHeader::try_from(row)?;
            let previous = item.status();
            batch.apply(edit, &mut item)?;
            if item.record().revision() != edit.expected_revision {
                validate_save(edit, item.record(), "work item")?;
                Self::write_item(&mut tx, parent, edit, &item, None).await?;
                if previous.changes_progress(item.status()) {
                    progress = Some(edit);
                }
            }
            items.push(item);
        }
        if let Some(edit) = progress {
            Self::advance(
                &mut tx,
                parent,
                parent.advance(project, edit)?,
                edit.actor,
                None,
            )
            .await?;
        }
        tx.commit().await.map_err(write_error)?;
        Ok(items)
    }

    async fn save_checked(
        &self,
        parent: WorkParent,
        edit: Edit,
        item: &WorkHeader,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        let record = item.record();
        validate_save(edit, record, "work item")?;
        let (mut tx, row) = if let Some(since) = unchanged_since {
            let mut tx = self.pool.begin_exclusive_write(edit.owner).await?;
            let row = Self::lock_parent(&mut tx, edit.owner, parent).await?;
            let kind = match parent {
                WorkParent::Project(_) => "task",
                WorkParent::Task { .. } => "subtask",
            };
            check_creation(&mut tx, edit, kind, since).await?;
            (tx, row)
        } else {
            self.begin(edit.owner, parent).await?
        };
        Self::save_locked(&mut tx, parent, &row, edit, item, None).await?;
        tx.commit().await.map_err(write_error)
    }

    async fn relocate(
        &self,
        source: Uuid,
        target: Uuid,
        edit: Edit,
        confirm_sharing: bool,
    ) -> DomainResult<WorkHeader> {
        self.move_to_project(source, target, edit, confirm_sharing)
            .await
    }

    async fn list_comments(
        &self,
        scope: CommentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<TaskComment>> {
        self.comment_page(scope, page).await
    }

    async fn post_comment(&self, scope: CommentScope, comment: &TaskComment) -> DomainResult<()> {
        self.insert_comment(scope, comment).await
    }

    async fn delete_comment(&self, scope: CommentScope, actor: Uuid, id: Uuid) -> DomainResult<()> {
        self.remove_comment(scope, actor, id).await
    }

    async fn assign(
        &self,
        parent: WorkParent,
        edit: Edit,
        assignees: &[Uuid],
    ) -> DomainResult<WorkHeader> {
        self.replace_assignees(parent, edit, assignees).await
    }
}
