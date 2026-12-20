use crate::repositories::PgViewRepository;

macro_rules! live {
    () => {
        " FROM project_views v JOIN records r USING (owner_id, id, kind)
          WHERE v.owner_id = $1 AND v.project_id = $2 AND r.deleted_at IS NULL "
    };
}

macro_rules! parent {
    () => {
        " EXISTS (SELECT 1 FROM records p WHERE p.owner_id = $1 AND p.id = $2
          AND p.kind = 'project' AND p.deleted_at IS NULL) "
    };
}

macro_rules! settings {
    () => {
        "r.revision, v.task_filter, v.sort_field, v.sort_direction, v.then_field, v.then_direction"
    };
}

macro_rules! select {
    ($ids:literal) => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at,
                    v.project_id, v.title, v.layout, v.sort_order, v.board_column_field_id, v.board_swimlane, v.table_grouping, v.table_column_widths, v.table_columns,
                    v.roadmap_start_field_id, v.roadmap_end_field_id,
                    (SELECT ", $ids, " FROM view_visible_fields s
                     WHERE s.owner_id=v.owner_id AND s.project_id=v.project_id AND s.view_id=v.id) AS visible_ids, ",
            settings!(),
            live!(),
            "AND",
            parent!()
        )
    };
}

pub(crate) const SETTINGS: &str = concat!(
    "SELECT v.layout, v.board_column_field_id, v.roadmap_start_field_id, v.roadmap_end_field_id, ",
    settings!(),
    live!(),
    "AND",
    parent!(),
    "AND v.id = $3"
);
impl PgViewRepository {
    pub(super) const GET: &'static str = concat!(
        select!("string_agg(s.field_id::text, ',')"),
        "AND v.id = $3"
    );
    pub(super) const LOCK_VIEW: &'static str = concat!(
        select!("string_agg(s.field_id::text, ',')"),
        "AND v.id = $3 ",
        "FOR UPDATE OF r"
    );
    pub(super) const LIST: &'static str = concat!(
        select!("string_agg(s.field_id::text, ',')"),
        "ORDER BY v.sort_order, v.id LIMIT $3 OFFSET $4"
    );
}

pub(crate) const TOTAL: &str = concat!("SELECT COUNT(*)", live!(), "HAVING", parent!());
pub(crate) const LAST: &str = concat!("SELECT MAX(v.sort_order)", live!());
pub(super) const ORDERED_VIEWS: &str = concat!(
    "SELECT v.id, v.sort_order",
    live!(),
    "ORDER BY v.sort_order, v.id"
);

pub(super) const SAVE_ORDER: &str = "WITH changed AS (
        UPDATE records r SET revision = revision + 1, updated_at = $3
        FROM project_views v
        WHERE v.project_id=$2 AND v.id=r.id AND r.owner_id=$1 AND v.owner_id=$1
          AND r.kind='project_view' AND r.id=ANY($4) AND r.deleted_at IS NULL
          AND r.updated_at <= $3 AND r.revision < 9223372036854775807
        RETURNING r.id
    )
    UPDATE project_views v SET sort_order = moved.rank
    FROM UNNEST($4::uuid[], $5::bigint[]) AS moved(id, rank) JOIN changed USING (id)
    WHERE v.owner_id=$1 AND v.project_id=$2 AND v.id=moved.id";

pub(super) const COPY_TASK_ORDER: &str =
    "INSERT INTO view_task_order (owner_id, project_id, view_id, task_id, rank)
     SELECT owner_id, project_id, $4, task_id, rank FROM view_task_order
     WHERE owner_id = $1 AND project_id = $2 AND view_id = $3";

pub(super) const COPY_WIP_LIMITS: &str =
    "INSERT INTO board_wip_limits (owner_id, project_id, view_id, lane_id, lane_kind, max_items)
     SELECT owner_id, project_id, $4, lane_id, lane_kind, max_items FROM board_wip_limits
     WHERE owner_id = $1 AND project_id = $2 AND view_id = $3";

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, 'project_view', $3, $3)";

pub(crate) const INSERT: &str =
    "INSERT INTO project_views (id, owner_id, project_id, title, layout, sort_order, task_filter,
        sort_field, sort_direction, then_field, then_direction, board_column_field_id, roadmap_start_field_id, roadmap_end_field_id, board_swimlane, table_grouping, table_column_widths, table_columns)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)";

pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = 'project_view' AND deleted_at IS NULL
       AND revision = $5 AND updated_at <= $1";

pub(crate) const UPDATE: &str =
    "UPDATE project_views SET title = $4, layout = $5, sort_order = $6, task_filter = $7,
        sort_field = $8, sort_direction = $9, then_field = $10, then_direction = $11, board_column_field_id = $12,
        roadmap_start_field_id = $13, roadmap_end_field_id = $14, board_swimlane = $15, table_grouping = $16, table_column_widths = $17, table_columns = $18
     WHERE id = $1 AND owner_id = $2 AND project_id = $3";

pub(crate) const SOURCE_FIELD: &str = "SELECT f.field_type
      FROM project_fields f JOIN records r USING (owner_id, id, kind)
      WHERE f.owner_id = $1 AND f.project_id = $2 AND f.id = $3 AND r.deleted_at IS NULL";

pub(crate) const ADVANCE: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
     WHERE owner_id = $2 AND id = $3 AND kind = 'project' AND deleted_at IS NULL
       AND revision = $4 AND updated_at <= $1 AND revision < 9223372036854775807";

pub(crate) const VIEW_ACTIVITY: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, views)
     VALUES ($1, $2, 'project', $3, $4, $5, TRUE)";
