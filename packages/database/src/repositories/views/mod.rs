//! All view writes serialize on the live project record. Read archive state in
//! a fresh statement after the lock, including when a concurrent archive just committed.

mod ordering;
pub(crate) mod row;
mod sql;

use std::collections::BTreeSet;

use async_trait::async_trait;
use milestones_core::{
    AggregateBy, AggregateField, BoardTasks, ColumnLane, DomainError, DomainResult, Edit,
    FieldType, NewView, PaginatedResult, PaginationOptions, ProjectHeader, ProjectView,
    RoadmapEdit, RoadmapTask, TaskFilter, TaskMove, ViewAggregates, ViewChange, ViewFilter,
    ViewRepository, ViewValues, WipLimit, WorkHeader,
};
use sqlx::{PgPool, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::PgProjectRepository;
use crate::repositories::activity::activity_error;
use crate::repositories::fields::field_type;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::projects::ProjectRow;
use crate::repositories::record::{stale, validate_create, validate_save};
use crate::repositories::views::row::{ViewRow, direction, field, layout, order, swimlane};

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.views.write.failed", error)
    }
}

fn missing(project: Uuid) -> DomainError {
    DomainError::not_found("Project", project.to_string())
}

fn check(rows: u64) -> DomainResult<()> {
    if rows != 1 {
        return Err(stale());
    }
    Ok(())
}

fn validate_source_kind(property: &str, kind: &str) -> DomainResult<()> {
    let message = match (property, kind) {
        ("boardColumnFieldId", "single_select" | "iteration") => return Ok(()),
        ("boardColumnFieldId", _) => "Choose a single-select or iteration field.",
        (_, "date") => return Ok(()),
        _ => "Choose a Date field.",
    };
    Err(DomainError::validation(message).with_field(property))
}

macro_rules! fields {
    ($query:expr, $view:ident) => {
        $query
            .bind($view.id())
            .bind($view.record().owner())
            .bind($view.project_id())
            .bind($view.title())
            .bind(layout($view.layout()))
            .bind(i64::from($view.order()))
            .bind($view.filter())
            .bind($view.sort().levels().first().map(field))
            .bind($view.sort().levels().first().map(direction))
            .bind($view.sort().levels().get(1).map(field))
            .bind($view.sort().levels().get(1).map(direction))
            .bind($view.board_column_field_id())
            .bind($view.roadmap_start_field_id())
            .bind($view.roadmap_end_field_id())
            .bind(swimlane($view.board_swimlane()))
            .bind($view.table_grouping().as_str())
            .bind(sqlx::types::Json($view.table_column_widths()))
            .bind($view.table_columns())
    };
}

#[async_trait]
pub(crate) trait ViewWriter {
    async fn insert_view(&mut self, view: &ProjectView) -> DomainResult<()>;
}

#[async_trait]
impl ViewWriter for Transaction<'_, Postgres> {
    async fn insert_view(&mut self, view: &ProjectView) -> DomainResult<()> {
        let record = view.record();
        validate_create(record.owner(), record, "view")?;
        sqlx::query(sql::INSERT_RECORD)
            .bind(view.id())
            .bind(record.owner())
            .bind(record.created_at().as_microsecond())
            .execute(&mut **self)
            .await
            .map_err(write_error)?;
        fields!(sqlx::query(sql::INSERT), view)
            .execute(&mut **self)
            .await
            .map_err(write_error)?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct PgViewRepository {
    pool: PgPool,
}

impl PgViewRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<(Transaction<'static, Postgres>, ProjectHeader)> {
        let mut tx = self.pool.begin_write(owner).await.map_err(write_error)?;
        sqlx::query_scalar::<_, Uuid>(concat!(
            "SELECT r.id FROM records r WHERE r.owner_id = $1 AND r.id = $2
             AND r.kind = 'project' AND r.deleted_at IS NULL ",
            "FOR UPDATE OF r"
        ))
        .bind(owner)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(write_error)?
        .ok_or_else(|| missing(id))?;
        let row = sqlx::query_as::<_, ProjectRow>(PgProjectRepository::GET)
            .bind(owner)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(write_error)?
            .ok_or_else(|| missing(id))?;
        Ok((tx, ProjectHeader::try_from(row)?))
    }

    async fn advance(
        tx: &mut Transaction<'_, Postgres>,
        project: &ProjectHeader,
        edit: Edit,
    ) -> DomainResult<()> {
        let result = sqlx::query(sql::ADVANCE)
            .bind(edit.at.as_microsecond())
            .bind(edit.owner)
            .bind(project.id())
            .bind(project.record().revision())
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        check(result.rows_affected())?;
        sqlx::query(sql::VIEW_ACTIVITY)
            .bind(project.record().owner())
            .bind(project.id())
            .bind(edit.owner)
            .bind(project.record().revision() + 1)
            .bind(edit.at.as_microsecond())
            .execute(&mut **tx)
            .await
            .map_err(activity_error)?;
        Ok(())
    }

    async fn validate_sources(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        view: &ProjectView,
        previous: [Option<Uuid>; 3],
    ) -> DomainResult<()> {
        for ((field, property), original) in [
            (view.board_column_field_id(), "boardColumnFieldId"),
            (view.roadmap_start_field_id(), "roadmapStartFieldId"),
            (view.roadmap_end_field_id(), "roadmapEndFieldId"),
        ]
        .into_iter()
        .zip(previous)
        {
            if let Some(field) = field
                && Some(field) != original
            {
                let kind = sqlx::query_scalar::<_, String>(sql::SOURCE_FIELD)
                    .bind(owner)
                    .bind(view.project_id())
                    .bind(field)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| DomainError::not_found("Field", field.to_string()))?;
                validate_source_kind(property, &kind)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn validate_filter_fields(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        project: Uuid,
        filter: &TaskFilter,
    ) -> DomainResult<()> {
        let failed = |err| DomainError::internal("database.views.filter.fields.failed", err);
        for (kind, message) in [
            (
                FieldType::Number,
                "Choose live Number fields from this project.",
            ),
            (
                FieldType::Date,
                "Choose live Date fields from this project.",
            ),
        ] {
            let fields: BTreeSet<_> = filter
                .field_references()
                .filter_map(|(id, expected)| (expected == kind).then_some(id))
                .collect();
            if fields.is_empty() {
                continue;
            }
            let mut query = QueryBuilder::<Postgres>::new(
                "SELECT COUNT(*) FROM project_fields f JOIN records r USING(owner_id, id, kind)
                 WHERE r.deleted_at IS NULL AND f.field_type = ",
            );
            query
                .push_bind(field_type(kind))
                .push(" AND f.owner_id = ")
                .push_bind(owner)
                .push(" AND f.project_id = ")
                .push_bind(project)
                .push(" AND f.id IN (");
            let mut ids = query.separated(", ");
            for &field in &fields {
                ids.push_bind(field);
            }
            ids.push_unseparated(")");
            let found = query
                .build_query_scalar::<i64>()
                .persistent(false)
                .fetch_one(&mut **tx)
                .await
                .map_err(failed)?;
            if usize::try_from(found).ok() != Some(fields.len()) {
                return Err(DomainError::validation(message).with_field("filter"));
            }
        }
        Ok(())
    }

    async fn replace_visible_fields(
        tx: &mut Transaction<'_, Postgres>,
        view: &ProjectView,
    ) -> DomainResult<()> {
        let owner = view.record().owner();
        sqlx::query(
            "DELETE FROM view_visible_fields WHERE owner_id=$1 AND project_id=$2 AND view_id=$3",
        )
        .bind(owner)
        .bind(view.project_id())
        .bind(view.id())
        .execute(&mut **tx)
        .await
        .map_err(write_error)?;
        if view.record().is_deleted() || view.visible_field_ids().is_empty() {
            return Ok(());
        }
        // A missing, deleted or out-of-scope ID rolls back the entire replacement.
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO view_visible_fields (owner_id, project_id, view_id, field_id)
             SELECT f.owner_id, f.project_id, ",
        );
        insert
            .push_bind(view.id())
            .push(
                ", f.id FROM project_fields f JOIN records r USING(owner_id, id, kind)
            WHERE r.deleted_at IS NULL AND f.owner_id=",
            )
            .push_bind(owner)
            .push(" AND f.project_id=")
            .push_bind(view.project_id())
            .push(" AND f.id IN (");
        let mut ids = insert.separated(", ");
        for &field in view.visible_field_ids() {
            ids.push_bind(field);
        }
        ids.push_unseparated(")");
        let result = insert
            .build()
            .persistent(false)
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        if result.rows_affected() != view.visible_field_ids().len() as u64 {
            return Err(
                DomainError::validation("Choose live fields from this project.")
                    .with_field("visibleFieldIds"),
            );
        }
        Ok(())
    }

    async fn save_record(
        tx: &mut Transaction<'_, Postgres>,
        edit: Edit,
        view: &ProjectView,
    ) -> DomainResult<()> {
        let record = view.record();
        validate_save(edit, record, "view")?;
        let result = sqlx::query(sql::UPDATE_RECORD)
            .bind(edit.at.as_microsecond())
            .bind(record.deleted_at().map(|at| at.as_microsecond()))
            .bind(edit.owner)
            .bind(edit.id)
            .bind(edit.expected_revision)
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        check(result.rows_affected())
    }

    async fn save(
        tx: &mut Transaction<'_, Postgres>,
        edit: Edit,
        view: &ProjectView,
    ) -> DomainResult<()> {
        Self::save_record(tx, edit, view).await?;
        if view.record().is_deleted() {
            sqlx::query(ordering::wip::CLEAR)
                .bind(edit.owner)
                .bind(view.project_id())
                .bind(edit.id)
                .execute(&mut **tx)
                .await
                .map_err(write_error)?;
            sqlx::query("DELETE FROM view_task_order WHERE owner_id = $1 AND project_id = $2 AND view_id = $3")
                .bind(edit.owner).bind(view.project_id()).bind(edit.id).execute(&mut **tx).await.map_err(write_error)?;
        } else {
            let updated = fields!(sqlx::query(sql::UPDATE), view)
                .execute(&mut **tx)
                .await
                .map_err(write_error)?;
            check(updated.rows_affected())?;
        }
        Ok(())
    }
}

#[async_trait]
impl ViewRepository for PgViewRepository {
    async fn field_values(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        tasks: &[Uuid],
    ) -> DomainResult<(i64, ViewValues)> {
        self.read_values(owner, project, view, filter, tasks).await
    }

    async fn tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)> {
        self.ordered_tasks(owner, project, view, filter, page).await
    }

    async fn roadmap_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<RoadmapTask>)> {
        self.read_roadmap_tasks(owner, project, view, filter, page)
            .await
    }

    async fn board_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, BoardTasks)> {
        self.read_board_tasks(owner, project, view, filter, page)
            .await
    }

    async fn aggregates(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<(i64, ViewAggregates)> {
        self.read_aggregates(owner, project, view, filter, field, group_by)
            .await
    }

    async fn iteration_progress(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<milestones_core::IterationProgress>)> {
        self.read_iteration_progress(owner, project, view, filter, page)
            .await
    }

    async fn set_dates(&self, project: Uuid, edit: Edit, dates: RoadmapEdit) -> DomainResult<i64> {
        self.save_dates(project, edit, dates).await
    }

    async fn move_task(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
    ) -> DomainResult<ProjectView> {
        self.place_task(project, edit, movement, None).await
    }

    async fn move_column(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
        lane: ColumnLane,
    ) -> DomainResult<ProjectView> {
        self.place_task(project, edit, movement, Some(lane)).await
    }

    async fn wip_status(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
    ) -> DomainResult<(i64, Vec<(WipLimit, u64)>)> {
        self.read_wip(owner, project, view, filter).await
    }

    async fn replace_wip(
        &self,
        project: Uuid,
        edit: Edit,
        limits: Vec<WipLimit>,
    ) -> DomainResult<i64> {
        self.save_wip(project, edit, limits).await
    }

    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectView>> {
        let rows = sqlx::query_as::<_, ViewRow>(Self::LIST)
            .bind(owner)
            .bind(project)
            .bind(i64::from(page.limit))
            .bind(i64::from(page.offset));
        let count = sqlx::query_scalar::<_, i64>(sql::TOTAL)
            .bind(owner)
            .bind(project);
        let (rows, total) =
            tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_optional(&self.pool))
                .map_err(|err| DomainError::internal("database.views.list.failed", err))?;
        let total = total.ok_or_else(|| missing(project))?;
        Ok(PaginatedResult {
            items: rows
                .into_iter()
                .map(ProjectView::try_from)
                .collect::<DomainResult<_>>()?,
            total: u64::try_from(total)
                .map_err(|err| DomainError::internal("database.views.count.invalid", err))?,
        })
    }

    async fn get(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<Option<ProjectView>> {
        let row = sqlx::query_as::<_, ViewRow>(Self::GET)
            .bind(owner)
            .bind(project)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| DomainError::internal("database.views.get.failed", err))?;
        row.map(ProjectView::try_from).transpose()
    }

    async fn create(
        &self,
        edit: Edit,
        id: Option<Uuid>,
        input: NewView,
    ) -> DomainResult<ProjectView> {
        let (mut tx, project) = self.begin(edit.owner, edit.id).await?;
        let last = sqlx::query_scalar::<_, Option<i64>>(sql::LAST)
            .bind(edit.owner)
            .bind(edit.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(write_error)?;
        let view = ProjectView::create(&project, edit, id, input, last.map(order).transpose()?)?;
        Self::validate_filter_fields(&mut tx, edit.owner, edit.id, &view.parsed_filter()?).await?;
        tx.insert_view(&view).await?;
        Self::advance(&mut tx, &project, edit).await?;
        tx.commit().await.map_err(write_error)?;
        Ok(view)
    }

    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: ViewChange,
    ) -> DomainResult<ProjectView> {
        let (mut tx, parent) = self.begin(edit.owner, project).await?;
        let row = sqlx::query_as::<_, ViewRow>(Self::GET)
            .bind(edit.owner)
            .bind(project)
            .bind(edit.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(write_error)?
            .ok_or_else(|| DomainError::not_found("View", edit.id.to_string()))?;
        let mut view = ProjectView::try_from(row)?;
        let live = sqlx::query_scalar::<_, i64>(sql::TOTAL)
            .bind(edit.owner)
            .bind(project)
            .fetch_one(&mut *tx)
            .await
            .map_err(write_error)?;
        let checks_filter = matches!(&change, ViewChange::Update(patch) if patch.filter.is_some());
        let previous_layout = view.layout();
        let visible = view.visible_field_ids().to_vec();
        let previous = [
            view.board_column_field_id(),
            view.roadmap_start_field_id(),
            view.roadmap_end_field_id(),
        ];
        let advance = view.apply(&parent, edit, change, live)?;
        Self::validate_sources(&mut tx, edit.owner, &view, previous).await?;
        if checks_filter {
            Self::validate_filter_fields(&mut tx, edit.owner, project, &view.parsed_filter()?)
                .await?;
        }
        if !view.record().is_deleted()
            && (view.layout() != previous_layout || view.board_column_field_id() != previous[0])
            && sqlx::query_scalar::<_, bool>(ordering::wip::HAS_LIMITS)
                .bind(edit.owner)
                .bind(project)
                .bind(edit.id)
                .fetch_one(&mut *tx)
                .await
                .map_err(write_error)?
        {
            return Err(DomainError::business_rule(
                "Clear WIP limits before changing columns or layout.",
                "WIP_LIMITS_IN_USE",
            ));
        }
        if view.record().revision() != edit.expected_revision {
            Self::save(&mut tx, edit, &view).await?;
        }
        if view.record().is_deleted() || view.visible_field_ids() != visible {
            Self::replace_visible_fields(&mut tx, &view).await?;
        }
        if advance {
            Self::advance(&mut tx, &parent, edit).await?;
        }
        tx.commit().await.map_err(write_error)?;
        Ok(view)
    }

    async fn duplicate(&self, project: Uuid, edit: Edit) -> DomainResult<ProjectView> {
        let (mut tx, parent) = self.begin(edit.owner, project).await?;
        let source = sqlx::query_as::<_, ViewRow>(Self::GET)
            .bind(edit.owner)
            .bind(project)
            .bind(edit.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(write_error)?
            .ok_or_else(|| DomainError::not_found("View", edit.id.to_string()))?;
        let last = sqlx::query_scalar::<_, i64>(sql::LAST)
            .bind(edit.owner)
            .bind(project)
            .fetch_one(&mut *tx)
            .await
            .map_err(write_error)?;
        let view = ProjectView::try_from(source)?.duplicate(&parent, edit, order(last)?)?;
        tx.insert_view(&view).await?;
        Self::replace_visible_fields(&mut tx, &view).await?;
        for copy in [sql::COPY_TASK_ORDER, sql::COPY_WIP_LIMITS] {
            sqlx::query(copy)
                .bind(edit.owner)
                .bind(project)
                .bind(edit.id)
                .bind(view.id())
                .execute(&mut *tx)
                .await
                .map_err(write_error)?;
        }
        Self::advance(&mut tx, &parent, edit).await?;
        tx.commit().await.map_err(write_error)?;
        Ok(view)
    }

    async fn move_view(&self, edit: Edit, view: Uuid, earlier: bool) -> DomainResult<()> {
        let (mut tx, project) = self.begin(edit.owner, edit.id).await?;
        let views = sqlx::query_as::<_, (Uuid, i64)>(sql::ORDERED_VIEWS)
            .bind(edit.owner)
            .bind(edit.id)
            .fetch_all(&mut *tx)
            .await
            .map_err(write_error)?
            .into_iter()
            .map(|(id, rank)| Ok((id, order(rank)?)))
            .collect::<DomainResult<Vec<_>>>()?;
        let changes = project.move_view(edit, view, earlier, views)?;
        if !changes.is_empty() {
            let (ids, ranks): (Vec<_>, Vec<_>) = changes
                .into_iter()
                .map(|(id, rank)| (id, i64::from(rank)))
                .unzip();
            let result = sqlx::query(sql::SAVE_ORDER)
                .bind(edit.owner)
                .bind(edit.id)
                .bind(edit.at.as_microsecond())
                .bind(&ids)
                .bind(ranks)
                .execute(&mut *tx)
                .await
                .map_err(write_error)?;
            if result.rows_affected() != ids.len() as u64 {
                return Err(stale());
            }
            Self::advance(&mut tx, &project, edit).await?;
        }
        tx.commit().await.map_err(write_error)?;
        Ok(())
    }
}
