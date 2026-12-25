//! A template copy never publishes an empty shell. The owner lock holds the source,
//! its privacy setting and its children stable until all destination rows commit.

use std::collections::BTreeMap;

use milestones_core::{CopyPlan, DomainError, DomainResult, validate_create};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;
use crate::repositories::projects::{PgProjectRepository, color, stale, status, write_error};
use crate::repositories::search::terms;

const CHILDREN: &str = "SELECT r.id, r.kind FROM records r JOIN (
    SELECT id FROM project_fields WHERE owner_id=$1 AND project_id=$2
    UNION ALL SELECT id FROM project_views WHERE owner_id=$1 AND project_id=$2
    UNION ALL SELECT id FROM labels WHERE owner_id=$1 AND project_id=$2
    UNION ALL SELECT id FROM work_items WHERE $3 AND owner_id=$1 AND project_id=$2
    UNION ALL SELECT id FROM label_assignments WHERE $3 AND active AND owner_id=$1 AND project_id=$2
) children USING (id) WHERE r.owner_id=$1 AND r.deleted_at IS NULL ORDER BY r.id";

// One map throughout the copy. IDs of shared labels stay unchanged. Options are scoped
// to their field, so match their board limits by field and position instead of ID alone.
macro_rules! mapped {
    ($sql:literal) => {
        concat!(
            "WITH names AS (SELECT * FROM unnest($1::uuid[], $2::uuid[]) AS n(old_id, new_id)) ",
            $sql
        )
    };
}

const RECORDS: &str = mapped!(
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     SELECT n.new_id, r.owner_id, r.kind, $4, $4 FROM names n JOIN records r ON r.id=n.old_id
     WHERE r.owner_id=$3"
);
const FIELDS: &str = mapped!(
    "INSERT INTO project_fields (id, owner_id, project_id, title, field_type, unit, sort_order)
     SELECT n.new_id, f.owner_id, $4, f.title, f.field_type, f.unit, f.sort_order
     FROM names n JOIN project_fields f ON f.id=n.old_id WHERE f.owner_id=$3"
);
const OPTIONS: &str = mapped!(
    "INSERT INTO project_field_options (id, owner_id, project_id, field_id, sort_order, color, name, description)
     SELECT uuidv7(), o.owner_id, $4, n.new_id, o.sort_order, o.color, o.name, o.description
     FROM names n JOIN project_field_options o ON o.field_id=n.old_id
     WHERE o.owner_id=$3 AND o.sort_order IS NOT NULL"
);
const LABELS: &str = mapped!(
    "INSERT INTO labels (id, owner_id, project_id, name, color, description)
     SELECT n.new_id, l.owner_id, $4, l.name, l.color, l.description
     FROM names n JOIN labels l ON l.id=n.old_id WHERE l.owner_id=$3"
);
const VIEWS: &str = mapped!(
    "INSERT INTO project_views (id, owner_id, project_id, title, layout, sort_order,
        board_column_field_id, roadmap_start_field_id, roadmap_end_field_id, board_swimlane,
        task_filter, sort_field, sort_direction, then_field, then_direction, table_grouping,
        table_column_widths, table_columns)
     SELECT n.new_id, v.owner_id, $4, v.title, v.layout, v.sort_order,
        board.new_id, start_field.new_id, end_field.new_id, v.board_swimlane,
        remapped.filter, v.sort_field, v.sort_direction, v.then_field, v.then_direction,
        v.table_grouping, remapped.widths::jsonb, ARRAY(SELECT jsonb_array_elements_text(remapped.columns::jsonb))
     FROM names n JOIN project_views v ON v.id=n.old_id
     JOIN unnest($5::uuid[], $6::text[], $7::text[], $8::text[]) AS remapped(id,filter,widths,columns)
        ON remapped.id=v.id
     LEFT JOIN names board ON board.old_id=v.board_column_field_id
     LEFT JOIN names start_field ON start_field.old_id=v.roadmap_start_field_id
     LEFT JOIN names end_field ON end_field.old_id=v.roadmap_end_field_id
     WHERE v.owner_id=$3"
);
const VISIBLE: &str = mapped!(
    "INSERT INTO view_visible_fields (owner_id, project_id, view_id, field_id)
     SELECT f.owner_id, $4, v.new_id, field.new_id
     FROM view_visible_fields f JOIN names v ON v.old_id=f.view_id
     JOIN names field ON field.old_id=f.field_id WHERE f.owner_id=$3"
);
const LIMITS: &str = mapped!(
    "INSERT INTO board_wip_limits (owner_id, project_id, view_id, lane_kind, lane_id, max_items)
     SELECT w.owner_id, $4, n.new_id, w.lane_kind, coalesce(fresh.id, w.lane_id), w.max_items
     FROM board_wip_limits w JOIN names n ON n.old_id=w.view_id
     JOIN project_views v ON v.id=w.view_id
     LEFT JOIN names f ON f.old_id=v.board_column_field_id
     LEFT JOIN project_field_options old ON old.owner_id=w.owner_id
        AND old.field_id=f.old_id AND old.id=w.lane_id AND w.lane_kind='single_select'
     LEFT JOIN project_field_options fresh ON fresh.owner_id=w.owner_id
        AND fresh.field_id=f.new_id AND fresh.sort_order=old.sort_order
     WHERE w.owner_id=$3 AND w.lane_kind <> 'iteration'
       AND (w.lane_kind <> 'single_select' OR fresh.id IS NOT NULL)"
);
const WORK: &str = mapped!(
    "INSERT INTO work_items (id, owner_id, project_id, parent_id, kind, title, title_key,
        description, priority, estimate_points, sort_order)
     SELECT n.new_id, w.owner_id, $4, parent.new_id, w.kind, w.title, w.title_key,
        w.description, w.priority, w.estimate_points, w.sort_order
     FROM names n JOIN work_items w ON w.id=n.old_id
     LEFT JOIN names parent ON parent.old_id=w.parent_id WHERE w.owner_id=$3"
);
const RANKS: &str = mapped!(
    "INSERT INTO view_task_order (owner_id, project_id, view_id, task_id, rank)
     SELECT o.owner_id, $4, v.new_id, task.new_id, o.rank
     FROM view_task_order o JOIN names v ON v.old_id=o.view_id
     JOIN names task ON task.old_id=o.task_id WHERE o.owner_id=$3"
);
const ASSIGNMENTS: &str = mapped!(
    "INSERT INTO label_assignments (id, owner_id, project_id, work_id, work_kind, label_id)
     SELECT n.new_id, a.owner_id, $4, task.new_id, a.work_kind, coalesce(label.new_id, a.label_id)
     FROM names n JOIN label_assignments a ON a.id=n.old_id
     JOIN names task ON task.old_id=a.work_id LEFT JOIN names label ON label.old_id=a.label_id
     WHERE a.owner_id=$3"
);
const HISTORY: &str = mapped!(
    "INSERT INTO record_activity (record_id, owner_id, user_id, kind, revision, occurred_at,
        title, description, status, start_date, end_date, goal_link, readme, icon, color, archived,
        priority, estimate, tracked_minutes, sort_order)
     SELECT n.new_id, $3, $3, r.kind, 1, r.created_at, true, true, true, true, true,
        r.kind='project', r.kind='project', r.kind='project', r.kind='project', r.kind='project',
        r.kind<>'project', r.kind<>'project', r.kind<>'project', r.kind<>'project'
     FROM names n JOIN records r ON r.id=n.new_id
     WHERE r.owner_id=$3 AND r.kind IN ('project','task','subtask')"
);
const SEARCH: &str = mapped!(
    "INSERT INTO search_documents (owner_id, id, kind, weight, terms)
     SELECT d.owner_id, n.new_id, d.kind, d.weight, d.terms
     FROM names n JOIN search_documents d ON d.id=n.old_id
     WHERE d.owner_id=$3 AND d.kind IN ('task','label')
     UNION ALL SELECT $3, $4, 'project', 3, $5
     UNION ALL SELECT $3, $4, 'project', 1, $6"
);

struct Names {
    old: Vec<Uuid>,
    new: Vec<Uuid>,
    fields: BTreeMap<Uuid, Uuid>,
}

impl Names {
    async fn read(tx: &mut Transaction<'_, Postgres>, plan: &CopyPlan) -> DomainResult<Self> {
        let owner = plan.project.record().owner();
        if plan.tasks {
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM work_items w JOIN records r USING (owner_id,id,kind)
                 WHERE w.owner_id=$1 AND w.project_id=$2 AND r.deleted_at IS NULL",
            )
            .bind(owner)
            .bind(plan.source)
            .fetch_one(&mut **tx)
            .await
            .map_err(write_error)?;
            CopyPlan::check_count(count as u64, milestones_core::MAX_COPIED_TASKS)?;
        }
        let children = sqlx::query_as::<_, (Uuid, String)>(CHILDREN)
            .bind(owner)
            .bind(plan.source)
            .bind(plan.tasks)
            .fetch_all(&mut **tx)
            .await
            .map_err(write_error)?;
        let mut names = Names {
            old: vec![plan.source],
            new: vec![plan.project.id()],
            fields: BTreeMap::new(),
        };
        for (old, kind) in children {
            let new = Uuid::now_v7();
            names.old.push(old);
            names.new.push(new);
            if matches!(kind.as_str(), "project_field" | "label") {
                names.fields.insert(old, new);
            }
        }
        Ok(names)
    }

    async fn views(&self, tx: &mut Transaction<'_, Postgres>, plan: &CopyPlan) -> sqlx::Result<()> {
        let owner = plan.project.record().owner();
        let rows = sqlx::query_as::<_, (Uuid, String, String, String)>(
            "SELECT id, task_filter, table_column_widths::text, array_to_json(table_columns)::text
             FROM project_views WHERE owner_id=$1 AND project_id=$2 AND id=ANY($3)",
        )
        .bind(owner)
        .bind(plan.source)
        .bind(&self.old)
        .fetch_all(&mut **tx)
        .await?;
        let (mut ids, mut filters, mut widths, mut columns) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (id, filter, width, column) in rows {
            ids.push(id);
            filters.push(CopyPlan::remap(&filter, &self.fields));
            widths.push(CopyPlan::remap(&width, &self.fields));
            columns.push(CopyPlan::remap(&column, &self.fields));
        }
        sqlx::query(VIEWS)
            .bind(&self.old)
            .bind(&self.new)
            .bind(owner)
            .bind(plan.project.id())
            .bind(ids)
            .bind(filters)
            .bind(widths)
            .bind(columns)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }
}

impl PgProjectRepository {
    pub(super) async fn copy_project(&self, plan: &CopyPlan) -> DomainResult<()> {
        let project = &plan.project;
        let owner = project.record().owner();
        validate_create(owner, project.record(), "project")?;
        let mut tx = self.pool.begin_exclusive_write(owner).await?;
        let revision: Option<i64> = sqlx::query_scalar(
            "SELECT revision FROM records WHERE owner_id=$1 AND id=$2 AND kind='project' AND deleted_at IS NULL",
        )
        .bind(owner).bind(plan.source).fetch_optional(&mut *tx).await.map_err(write_error)?;
        if revision != Some(plan.revision) {
            return Err(stale());
        }
        if let Some(goal) = project.goal_id() {
            let live = sqlx::query_scalar::<_, Uuid>(Self::PARENTS)
                .bind(owner)
                .bind(goal)
                .bind(None::<Uuid>)
                .fetch_optional(&mut *tx)
                .await
                .map_err(write_error)?;
            if live.is_none() {
                return Err(DomainError::not_found("Goal", goal.to_string()));
            }
        }
        let names = Names::read(&mut tx, plan).await?;
        let query = |sql| {
            sqlx::query(sql)
                .bind(&names.old)
                .bind(&names.new)
                .bind(owner)
        };
        query(RECORDS)
            .bind(project.record().created_at().as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        bind_project!(sqlx::query(Self::INSERT), project)
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        sqlx::query(
            "INSERT INTO assistant_project_preferences (owner_id, project_id, excluded)
             SELECT owner_id, $3, true FROM assistant_project_preferences
             WHERE owner_id=$1 AND project_id=$2 AND excluded",
        )
        .bind(owner)
        .bind(plan.source)
        .bind(project.id())
        .execute(&mut *tx)
        .await
        .map_err(write_error)?;
        for sql in [FIELDS, OPTIONS, LABELS] {
            query(sql)
                .bind(project.id())
                .execute(&mut *tx)
                .await
                .map_err(write_error)?;
        }
        names.views(&mut tx, plan).await.map_err(write_error)?;
        for sql in [VISIBLE, LIMITS, WORK, RANKS, ASSIGNMENTS] {
            query(sql)
                .bind(project.id())
                .execute(&mut *tx)
                .await
                .map_err(write_error)?;
        }
        query(HISTORY)
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        let fields = project.fields();
        let body = format!("{}\n{}", fields.presentation.description, fields.readme);
        query(SEARCH)
            .bind(project.id())
            .bind(terms(&fields.title))
            .bind(terms(&body))
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        tx.commit().await.map_err(write_error)
    }
}
