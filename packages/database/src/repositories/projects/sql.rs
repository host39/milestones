//! Only the date codecs and parent-lock syntax differ between these queries.

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
    VALUES ($1, $2, 'project', $3, $3)";

pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = 'project' AND deleted_at IS NULL
       AND revision = $5 AND created_at = $6 AND updated_at <= $1";

pub(crate) const COUNTS: &str = "SELECT COUNT(*) FILTER (WHERE p.status = 'open') AS open,
            COUNT(*) FILTER (WHERE p.status = 'in_progress') AS in_progress,
            COUNT(*) FILTER (WHERE p.status = 'completed') AS completed
     FROM goals g JOIN records r USING (owner_id, id, kind)
     LEFT JOIN (
       SELECT p.owner_id, p.goal_id, p.status
       FROM projects p JOIN records pr USING (owner_id, id, kind)
       WHERE pr.deleted_at IS NULL AND NOT p.archived AND p.owner_id = $1 AND p.goal_id = $2
     ) p ON p.owner_id = g.owner_id AND p.goal_id = g.id
     WHERE g.owner_id = $1 AND g.id = $2 AND r.deleted_at IS NULL
     GROUP BY g.id";

macro_rules! children {
    () => {
        "SELECT id FROM work_items WHERE owner_id = $1 AND project_id = $2
         UNION ALL SELECT id FROM project_fields WHERE owner_id = $1 AND project_id = $2
         UNION ALL SELECT id FROM project_views WHERE owner_id = $1 AND project_id = $2"
    };
}

pub(crate) const LIVE_CHILDREN: &str = concat!(
    "SELECT COUNT(*) FROM records WHERE owner_id = $1 AND deleted_at IS NULL AND id IN (",
    children!(),
    ")"
);

pub(crate) const DELETE_CHILDREN: &str = concat!(
    "UPDATE records SET revision = revision + 1, updated_at = $3, deleted_at = $3
     WHERE owner_id = $1 AND kind IN ('task', 'subtask', 'project_view', 'project_field') AND deleted_at IS NULL
       AND updated_at <= $3 AND revision < 9223372036854775807 AND id IN (",
    children!(),
    ")"
);

macro_rules! project_filter {
    () => {
        " FROM projects p JOIN records r USING (owner_id, id, kind)
        WHERE p.owner_id = $1 AND r.deleted_at IS NULL "
    };
    (page) => {
        concat!(
            project_filter!(),
            "AND p.archived = $2 AND ($3 OR p.goal_id IS NOT DISTINCT FROM $4) "
        )
    };
}

pub(crate) const TOTAL: &str = concat!("SELECT COUNT(*)", project_filter!(page));

pub(crate) const WEIGHTED_PROGRESS: &str = concat!(
    "SELECT COALESCE(SUM(w.estimate_points) FILTER (WHERE w.status = 'done'), 0.0) AS done_points,
            COALESCE(SUM(w.estimate_points), 0.0) AS total_points
     FROM work_items w JOIN records r USING (owner_id, id, kind)
     WHERE w.owner_id = $1 AND w.project_id = $2 AND w.parent_id IS NULL
       AND r.deleted_at IS NULL AND w.estimate_points > 0
     HAVING EXISTS (SELECT 1",
    project_filter!(),
    "AND p.id = $2)"
);

pub(crate) const CREATED: &str = "INSERT INTO record_activity
    (record_id, owner_id, kind, user_id, revision, occurred_at, goal_link, title, description,
     readme, icon, color, archived, status, start_date, end_date)
    VALUES ($1, $2, 'project', $2, 1, $3, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE)";

macro_rules! project_queries {
    ($name:ident, $lock:literal, $read:literal, $start:literal, $end:literal) => {
        impl $name {
            pub(crate) const PARENTS: &'static str = concat!(
                "SELECT r.id FROM records r JOIN goals g USING (owner_id, id, kind)
                 WHERE r.owner_id = $1 AND r.id IN ($2, $3) AND r.deleted_at IS NULL
                 ORDER BY r.id ",
                $lock
            );
            pub(crate) const INSERT: &'static str = concat!(
                "INSERT INTO projects (id, owner_id, goal_id, title, short_description,
                 readme, icon, color, archived, status, start_date, end_date)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, ",
                $start,
                ", ",
                $end,
                ")"
            );
            pub(crate) const CHANGED: &'static str = concat!(
                "INSERT INTO record_activity
                 (record_id, owner_id, kind, user_id, revision, occurred_at, deleted, goal_link,
                  title, description, readme, icon, color, archived, status, start_date, end_date)
                 SELECT id, owner_id, kind, $2, $14, $15, $16, goal_id IS DISTINCT FROM $3,
                        title IS DISTINCT FROM $4, short_description IS DISTINCT FROM $5,
                        readme IS DISTINCT FROM $6, icon IS DISTINCT FROM $7, color IS DISTINCT FROM $8,
                        archived IS DISTINCT FROM $9, status IS DISTINCT FROM $10,
                        start_date IS DISTINCT FROM ", $start, ", end_date IS DISTINCT FROM ", $end,
                " FROM projects WHERE id = $1 AND owner_id = $2 AND goal_id IS NOT DISTINCT FROM $13"
            );
            pub(crate) const UPDATE: &'static str = concat!(
                "UPDATE projects SET goal_id = $3, title = $4, short_description = $5,
                 readme = $6, icon = $7, color = $8, archived = $9, status = $10,
                 start_date = ",
                $start,
                ", end_date = ",
                $end,
                " WHERE id = $1 AND owner_id = $2 AND goal_id IS NOT DISTINCT FROM $13
                    AND (status = 'completed') = ($10 = 'completed')"
            );
            pub(crate) const GET: &'static str =
                concat!(columns!(), $read, project_filter!(), "AND p.id = $2");
            pub(crate) const LIST: &'static str = concat!(
                columns!(),
                $read,
                project_filter!(page),
                "ORDER BY p.id LIMIT $5 OFFSET $6"
            );
        }
    };
}

macro_rules! columns {
    () => {
        "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
             p.goal_id, p.title, p.short_description, p.readme, p.icon, p.color,
             p.archived, p.status, "
    };
}

use crate::repositories::{PgProjectRepository, SqliteProjectRepository};

project_queries!(
    PgProjectRepository,
    "FOR SHARE OF r",
    "to_char(p.start_date, 'YYYY-MM-DD') AS start_date, to_char(p.end_date, 'YYYY-MM-DD') AS end_date",
    "$11::text::date",
    "$12::text::date"
);
project_queries!(
    SqliteProjectRepository,
    "",
    "p.start_date, p.end_date",
    "$11",
    "$12"
);
