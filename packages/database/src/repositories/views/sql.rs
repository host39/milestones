use crate::repositories::{PgViewRepository, SqliteViewRepository};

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
                    v.project_id, v.title, v.layout, v.sort_order, v.board_column_field_id, v.board_swimlane,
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
macro_rules! queries {
    ($repo:ident, $ids:literal, $lock:literal) => {
        impl $repo {
            pub(super) const GET: &'static str = concat!(select!($ids), "AND v.id = $3");
            pub(super) const LOCK_VIEW: &'static str =
                concat!(select!($ids), "AND v.id = $3 ", $lock);
            pub(super) const LIST: &'static str = concat!(
                select!($ids),
                "ORDER BY v.sort_order, v.id LIMIT $3 OFFSET $4"
            );
        }
    };
}

queries!(
    PgViewRepository,
    "string_agg(s.field_id::text, ',')",
    "FOR UPDATE OF r"
);
queries!(SqliteViewRepository, "group_concat(hex(s.field_id))", "");

pub(crate) const TOTAL: &str = concat!("SELECT COUNT(*)", live!(), "HAVING", parent!());
pub(crate) const LAST: &str = concat!("SELECT MAX(v.sort_order)", live!());

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, 'project_view', $3, $3)";

pub(crate) const INSERT: &str =
    "INSERT INTO project_views (id, owner_id, project_id, title, layout, sort_order, task_filter,
        sort_field, sort_direction, then_field, then_direction, board_column_field_id, roadmap_start_field_id, roadmap_end_field_id, board_swimlane)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)";

pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = 'project_view' AND deleted_at IS NULL
       AND revision = $5 AND updated_at <= $1";

pub(crate) const UPDATE: &str =
    "UPDATE project_views SET title = $4, layout = $5, sort_order = $6, task_filter = $7,
        sort_field = $8, sort_direction = $9, then_field = $10, then_direction = $11, board_column_field_id = $12,
        roadmap_start_field_id = $13, roadmap_end_field_id = $14, board_swimlane = $15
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
