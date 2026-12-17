//! The sibling key is always (owner, project, nullable parent task). The schema
//! enforces that only a top-level task can have a null parent.

use crate::repositories::{PgWorkRepository, SqliteWorkRepository};

macro_rules! siblings {
    () => {
        " FROM work_items w JOIN records r USING (owner_id, id, kind)
          WHERE w.owner_id = $1 AND w.project_id = $2
            AND w.parent_id IS NOT DISTINCT FROM $3 AND r.deleted_at IS NULL "
    };
}

macro_rules! live_parent {
    () => {
        "EXISTS (SELECT 1 FROM projects p JOIN records pr USING (owner_id, id, kind)
                 WHERE p.owner_id = $1 AND p.id = $2 AND pr.deleted_at IS NULL)
         AND ($3 IS NULL OR EXISTS (
              SELECT 1 FROM work_items t JOIN records tr USING (owner_id, id, kind)
              WHERE t.owner_id = $1 AND t.project_id = $2 AND t.id = $3
                AND t.kind = 'task' AND tr.deleted_at IS NULL)) "
    };
}

macro_rules! counts {
    () => {
        "COUNT(*) AS total, COUNT(*) FILTER (WHERE w.status = 'done') AS done"
    };
}

// PostgreSQL can return an old joined project status when FOR UPDATE OF records
// waits. Read status with the resulting counts in a fresh statement under the lock.
pub(crate) const PROJECT_PROGRESS: &str = concat!(
    "SELECT (SELECT status FROM projects WHERE owner_id = $1 AND id = $2) AS status, ",
    counts!(),
    siblings!()
);

// A missing live parent yields no row. A live parent with no children yields 0/0.
pub(crate) const TOTALS: &str =
    concat!("SELECT ", counts!(), siblings!(), "HAVING ", live_parent!());

pub(super) const LINK_TARGET: &str = concat!(
    "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision ",
    siblings!(),
    "AND w.id = $4 AND ",
    live_parent!()
);

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, $3, $4, $4)";

pub(crate) const SAVE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = $5 AND deleted_at IS NULL
       AND revision = $6 AND created_at = $7 AND updated_at <= $1";

pub(crate) const ADVANCE: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
     WHERE owner_id = $2 AND id = $3 AND revision = $4 AND deleted_at IS NULL";

pub(crate) const MOVE_STATUS: &str =
    "UPDATE work_items SET status = $1 WHERE owner_id = $2 AND project_id = $3
     AND id = $4 AND kind = 'task' AND status = $5";

pub(crate) const CREATED: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at,
        title, description, status, priority, estimate, tracked_minutes, sort_order, start_date, end_date)
     VALUES ($1, $2, $3, $1, 1, $4, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE)";

pub(crate) const DELETED: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, deleted)
     VALUES ($1, $2, $3, $1, $4, $5, TRUE)";

pub(crate) const LANE_ACTIVITY: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, status)
     VALUES ($1, $2, 'task', $1, $3, $4, TRUE)";

pub(crate) const PROGRESS_ACTIVITY: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, progress, status)
     VALUES ($1, $2, $3, $4, $5, $6, TRUE, $7)";

pub(crate) const SET_STATUS: &str =
    "UPDATE projects SET status = $1 WHERE owner_id = $2 AND id = $3";

pub(crate) const LIVE_LEAVES: &str = concat!("SELECT COUNT(*)", siblings!());

pub(crate) const DELETE_LEAVES: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $4, deleted_at = $4
     WHERE owner_id = $1 AND kind = 'subtask' AND deleted_at IS NULL
       AND updated_at <= $4 AND revision < 9223372036854775807
       AND id IN (SELECT id FROM work_items WHERE owner_id = $1 AND project_id = $2 AND parent_id = $3)";

macro_rules! columns {
    ($dates:literal) => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, w.status,
                 w.title, w.description, w.priority, w.estimate_points,
                 w.tracked_minutes, w.sort_order, ",
            $dates,
            siblings!(),
            "AND ",
            live_parent!()
        )
    };
}

pub(crate) const PLANNING_SCOPE: &str =
    " FROM work_items w JOIN records r USING (owner_id, id, kind)
      JOIN projects p ON p.owner_id = w.owner_id AND p.id = w.project_id
      JOIN records pr ON pr.owner_id = p.owner_id AND pr.id = p.id AND pr.kind = p.kind
      JOIN work_items root ON root.owner_id = w.owner_id AND root.project_id = w.project_id
        AND root.id = COALESCE(w.parent_id, w.id) AND root.kind = 'task'
      JOIN records rr ON rr.owner_id = root.owner_id AND rr.id = root.id AND rr.kind = root.kind
      WHERE r.deleted_at IS NULL AND pr.deleted_at IS NULL AND rr.deleted_at IS NULL
        AND NOT p.archived AND w.owner_id = ";

pub(crate) const OPEN_TASKS: &str =
    " AND w.kind = 'task' AND w.parent_id IS NULL AND w.status IN ('todo', 'in_progress')";

pub(crate) const OPEN_ORDER: &str =
    " ORDER BY w.due_date ASC NULLS LAST, w.project_id, w.sort_order, w.id LIMIT ";

pub(crate) const PLANNING_GOAL: &str =
    " AND EXISTS (SELECT 1 FROM records gr WHERE gr.owner_id = p.owner_id
      AND gr.id = p.goal_id AND gr.kind = 'goal' AND gr.deleted_at IS NULL))";

pub(crate) const PLANNING_ORDER: &str = " ORDER BY w.project_id, root.sort_order, root.id, (w.parent_id IS NOT NULL), w.sort_order, w.id LIMIT ";

macro_rules! work_queries {
    ($name:ident, $lock:literal, $dates:literal, $start:literal, $due:literal) => {
        impl $name {
            pub(crate) const PLANNING_COLUMNS: &'static str = concat!(
                "SELECT w.project_id, w.parent_id, r.id, r.owner_id, r.created_at, r.updated_at,
                 r.revision, w.status, w.title, w.description, w.priority, w.estimate_points,
                 w.tracked_minutes, w.sort_order, ", $dates
            );
            pub(crate) const PROJECT:&'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision
                 FROM projects p JOIN records r USING (owner_id, id, kind)
                 WHERE p.owner_id = $1 AND p.id = $2 AND r.deleted_at IS NULL ", $lock);
            pub(crate) const TASK:&'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision
                 FROM work_items w JOIN records r USING (owner_id, id, kind)
                 WHERE w.owner_id = $1 AND w.project_id = $2 AND w.id = $3
                   AND w.kind = 'task' AND r.deleted_at IS NULL ", $lock);
            pub(super) const LOCK_LINK_TARGET: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision ",
                siblings!(), "AND w.id = $4 ", $lock);
            pub(crate) const PREVIOUS:&'static str = concat!(
                "SELECT w.status",siblings!(),"AND w.id = $4 ",$lock);
            pub(crate) const GET:&'static str =concat!(columns!($dates),"AND w.id = $4");
            pub(crate) fn batch_query(count: usize) -> String {
                // Only placeholder numbers are interpolated. Each task ID is bound below the project lock.
                let ids = (4..4+count).map(|n| format!("${n}")).collect::<Vec<_>>().join(",");
                format!(concat!(columns!($dates), "AND w.id IN ({}) ORDER BY r.id ", $lock), ids)
            }
            pub(crate) const LIST:&'static str=concat!(columns!($dates),"ORDER BY w.sort_order, w.id LIMIT $4 OFFSET $5");
            pub(crate) const INSERT:&'static str=concat!(
                "INSERT INTO work_items (owner_id, project_id, parent_id, id, kind, title, description,
                 status, priority, estimate_points, tracked_minutes, sort_order, start_date, due_date, title_key)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,", $start, ",", $due, ",$15)");
            pub(crate) const CHANGED: &'static str = concat!(
                "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at,
                    title, description, status, priority, estimate, tracked_minutes, sort_order, start_date, end_date)
                 SELECT owner_id, id, kind, $1, $15, $16,
                        title IS DISTINCT FROM $6, description IS DISTINCT FROM $7,
                        status IS DISTINCT FROM $8, priority IS DISTINCT FROM $9,
                        estimate_points IS DISTINCT FROM $10, tracked_minutes IS DISTINCT FROM $11,
                        sort_order IS DISTINCT FROM $12, start_date IS DISTINCT FROM ", $start,
                        ", due_date IS DISTINCT FROM ", $due,
                " FROM work_items WHERE owner_id = $1 AND project_id = $2 AND parent_id IS NOT DISTINCT FROM $3
                    AND id = $4 AND kind = $5"
            );
            pub(crate) const UPDATE:&'static str=concat!(
                "UPDATE work_items SET title = $6, description = $7, status = $8, priority = $9,
                 estimate_points = $10, tracked_minutes = $11, sort_order = $12,
                 start_date = ",$start,", due_date = ", $due, ", title_key = $15",
                " WHERE owner_id = $1 AND project_id = $2 AND parent_id IS NOT DISTINCT FROM $3
                    AND id = $4 AND kind = $5");
        }
    };
}

work_queries!(
    PgWorkRepository,
    "FOR UPDATE OF r",
    "to_char(w.start_date,'YYYY-MM-DD') AS start_date, to_char(w.due_date,'YYYY-MM-DD') AS due_date",
    "$13::text::date",
    "$14::text::date"
);
work_queries!(
    SqliteWorkRepository,
    "",
    "w.start_date, w.due_date",
    "$13",
    "$14"
);
