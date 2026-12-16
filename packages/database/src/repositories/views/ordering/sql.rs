use crate::repositories::{PgViewRepository, SqliteViewRepository};

// A repeatable snapshot keeps this revision and count paired with the page,
// including a valid but empty page after the last task.
pub(super) const COUNT: &str = "SELECT r.revision,
        (SELECT COUNT(*) FROM work_items w JOIN records t USING(owner_id, id, kind)
         WHERE w.owner_id = v.owner_id AND w.project_id = v.project_id
           AND w.kind = 'task' AND t.deleted_at IS NULL";

pub(super) const VIEW: &str = ") FROM project_views v JOIN records r USING (owner_id, id, kind)
     JOIN records p ON p.owner_id = v.owner_id AND p.id = v.project_id AND p.kind = 'project'
     WHERE r.deleted_at IS NULL AND p.deleted_at IS NULL AND v.owner_id = ";

macro_rules! joins {
    () => {
        " FROM work_items w JOIN records r USING (owner_id, id, kind)
          LEFT JOIN view_task_order o ON o.owner_id = w.owner_id AND o.project_id = w.project_id
            AND o.view_id = "
    };
}

macro_rules! tasks {
    () => {
        concat!(joins!(), "$3 AND o.task_id = w.id
          WHERE w.owner_id = $1 AND w.project_id = $2 AND w.kind = 'task' AND r.deleted_at IS NULL ")
    };
}

macro_rules! ordering {
    () => {
        " ORDER BY o.rank ASC NULLS LAST, w.sort_order, w.id "
    };
}

pub(super) const ORDER: &str = ordering!();

macro_rules! lane {
    () => {
        concat!(
            "SELECT w.id, o.rank, ROW_NUMBER() OVER (",
            ordering!(),
            ") AS slot",
            tasks!(),
            "AND (CAST($4 AS TEXT) IS NULL OR w.status = $4) "
        )
    };
}

// The database resolves the live adjacency in a single scan. Only the current
// position and two anchor positions/ranks need to cross the driver boundary.
pub(super) const POSITIONS: &str = concat!(
    "WITH lane AS (",
    lane!(),
    ")
     SELECT COUNT(*) FILTER (WHERE id <> $5),
            MAX(slot) FILTER (WHERE id = $5),
            MAX(slot) FILTER (WHERE id = $6),
            MAX(slot) FILTER (WHERE id = $7),
            MAX(rank) FILTER (WHERE id = $6),
            MAX(rank) FILTER (WHERE id = $7)
     FROM lane"
);

macro_rules! upsert {
    () => {
        " ON CONFLICT (owner_id, project_id, view_id, task_id) DO UPDATE SET rank = excluded.rank"
    };
}

pub(super) const SPACE: &str = concat!(
    "WITH lane AS (",
    lane!(),
    "AND w.id <> $5)
     INSERT INTO view_task_order (owner_id, project_id, view_id, task_id, rank)
     SELECT $1, $2, $3, id, slot * $6 FROM lane WHERE TRUE",
    upsert!()
);

pub(super) const PLACE: &str = concat!(
    "INSERT INTO view_task_order (owner_id, project_id, view_id, task_id, rank)
     VALUES ($1, $2, $3, $4, $5)",
    upsert!()
);

macro_rules! queries {
    ($name:ident, $lock:literal, $dates:literal, $cast:literal) => {
        impl $name {
            pub(super) const LOCK_VIEW: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                        v.project_id, v.title, v.layout, v.sort_order
                 FROM project_views v JOIN records r USING (owner_id, id, kind)
                 WHERE v.owner_id = $1 AND v.project_id = $2 AND v.id = $3 AND r.deleted_at IS NULL ", $lock
            );
            pub(super) const LOCK_TASKS: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, w.status
                 FROM work_items w JOIN records r USING (owner_id, id, kind)
                 WHERE w.owner_id = $1 AND w.project_id = $2 AND w.kind = 'task'
                   AND w.id IN ($3, $4, $5) AND r.deleted_at IS NULL ORDER BY w.id ", $lock
            );
            pub(super) const DATE_CAST: &'static str = $cast;
            pub(super) const ORDERED: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, w.status,
                        w.title, w.description, w.priority, w.estimate_points, w.tracked_minutes,
                        w.sort_order, ", $dates, joins!()
            );
        }
    };
}

queries!(
    PgViewRepository,
    "FOR UPDATE OF r",
    "to_char(w.start_date,'YYYY-MM-DD') AS start_date, to_char(w.due_date,'YYYY-MM-DD') AS due_date",
    "::text::date"
);
queries!(SqliteViewRepository, "", "w.start_date, w.due_date", "");
