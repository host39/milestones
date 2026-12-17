use crate::repositories::{PgViewRepository, SqliteViewRepository};

macro_rules! rows {
    () => {
        " FROM work_items w JOIN records r USING (owner_id, id, kind) "
    };
}

pub(super) const ROWS: &str = rows!();

pub(super) const BOARD_OPTION_ASSIGNMENTS: &str =
    "SELECT v.task_id, v.option_id FROM task_field_values v
    JOIN project_field_options o ON o.owner_id = v.owner_id AND o.project_id = v.project_id
      AND o.field_id = v.field_id AND o.id = v.option_id AND o.sort_order IS NOT NULL
    WHERE v.field_type = 'single_select' AND v.owner_id = ";

pub(super) const BOARD_ITERATION_ASSIGNMENTS: &str =
    "SELECT v.task_id, v.iteration_id FROM task_field_values v
    JOIN project_field_iterations i ON i.owner_id = v.owner_id AND i.project_id = v.project_id
      AND i.field_id = v.field_id AND i.id = v.iteration_id
    WHERE v.field_type = 'iteration' AND v.owner_id = ";

macro_rules! joins {
    () => {
        concat!(
            rows!(),
            "LEFT JOIN view_task_order o ON o.owner_id = w.owner_id AND o.project_id = w.project_id
            AND o.view_id = "
        )
    };
}

macro_rules! tasks {
    () => {
        concat!(joins!(), "$3 AND o.task_id = w.id
          LEFT JOIN task_field_values v ON v.owner_id = w.owner_id AND v.project_id = w.project_id
            AND v.task_id = w.id AND v.field_id = $5
          WHERE w.owner_id = $1 AND w.project_id = $2 AND w.kind = 'task' AND r.deleted_at IS NULL ")
    };
}

macro_rules! manual {
    () => {
        "o.rank ASC NULLS LAST, w.sort_order, w.id "
    };
}

pub(super) const MANUAL: &str = manual!();

macro_rules! lane {
    () => {
        concat!(
            "SELECT w.id, o.rank, ROW_NUMBER() OVER (ORDER BY ",
            manual!(),
            ") AS slot",
            tasks!(),
            "AND (CAST($4 AS TEXT) IS NULL OR w.status = $4)
             AND ($5 IS NULL OR (v.option_id IS NOT DISTINCT FROM $6
                 AND v.iteration_id IS NOT DISTINCT FROM $7)) "
        )
    };
}

// The database resolves the live adjacency in a single scan. Only the current
// position and two anchor positions/ranks need to cross the driver boundary.
pub(super) const POSITIONS: &str = concat!(
    "WITH lane AS (",
    lane!(),
    ")
     SELECT COUNT(*) FILTER (WHERE id <> $8),
            MAX(slot) FILTER (WHERE id = $8),
            MAX(slot) FILTER (WHERE id = $9),
            MAX(slot) FILTER (WHERE id = $10),
            MAX(rank) FILTER (WHERE id = $9),
            MAX(rank) FILTER (WHERE id = $10)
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
    "AND w.id <> $8)
     INSERT INTO view_task_order (owner_id, project_id, view_id, task_id, rank)
     SELECT $1, $2, $3, id, slot * $9 FROM lane WHERE TRUE",
    upsert!()
);

pub(super) const PLACE: &str = concat!(
    "INSERT INTO view_task_order (owner_id, project_id, view_id, task_id, rank)
     VALUES ($1, $2, $3, $4, $5)",
    upsert!()
);

macro_rules! queries {
    ($name:ident, $lock:literal, $dates:literal, $value_date:literal, $cast:literal, $collation:literal) => {
        impl $name {
            pub(super) const LOCK_VIEW: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                        v.project_id, v.title, v.layout, v.task_filter, v.sort_order, v.board_column_field_id,
                        v.roadmap_start_field_id, v.roadmap_end_field_id, v.board_swimlane,
                        v.sort_field, v.sort_direction, v.then_field, v.then_direction
                 FROM project_views v JOIN records r USING (owner_id, id, kind)
                 WHERE v.owner_id = $1 AND v.project_id = $2 AND v.id = $3 AND r.deleted_at IS NULL ", $lock
            );
            pub(super) const LOCK_DATES: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, w.status,
                        w.title, w.description, w.priority, w.estimate_points, w.tracked_minutes,
                        w.sort_order, ", $dates, "
                 FROM work_items w JOIN records r USING (owner_id, id, kind)
                 WHERE w.owner_id = $1 AND w.project_id = $2 AND w.id = $3 AND w.kind = 'task'
                   AND r.deleted_at IS NULL ", $lock
            );
            pub(super) const SET_DATES: &'static str = concat!(
                "UPDATE work_items SET start_date = $4", $cast, ", due_date = $5", $cast, "
                 WHERE owner_id = $1 AND project_id = $2 AND id = $3 AND kind = 'task'"
            );
            pub(super) const LOCK_TASKS: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, w.status
                 FROM work_items w JOIN records r USING (owner_id, id, kind)
                 WHERE w.owner_id = $1 AND w.project_id = $2 AND w.kind = 'task'
                   AND w.id IN ($3, $4, $5) AND r.deleted_at IS NULL ORDER BY w.id ", $lock
            );
            pub(super) const NAME_COLLATION: &'static str = $collation;
            pub(super) const DATE_CAST: &'static str = $cast;
            pub(super) const ORDERED: &'static str = concat!(
                "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, w.status,
                        w.title, w.description, w.priority, w.estimate_points, w.tracked_minutes,
                        w.sort_order, ", $dates, joins!()
            );
            pub(super) const ROADMAP_DATE_VALUES: &'static str = concat!(
                "SELECT v.task_id, v.field_id, ", $value_date,
                " FROM task_field_values v
                  JOIN project_fields f ON f.owner_id = v.owner_id AND f.project_id = v.project_id
                      AND f.id = v.field_id AND f.field_type = v.field_type
                  JOIN records r ON r.owner_id = f.owner_id AND r.id = f.id AND r.kind = f.kind
                  WHERE v.field_type = 'date' AND r.deleted_at IS NULL AND v.owner_id = "
            );
        }
    };
}

queries!(
    PgViewRepository,
    "FOR UPDATE OF r",
    "to_char(w.start_date,'YYYY-MM-DD') AS start_date, to_char(w.due_date,'YYYY-MM-DD') AS due_date",
    "to_char(v.date_value,'YYYY-MM-DD')",
    "::text::date",
    r#" COLLATE "C""#
);
queries!(
    SqliteViewRepository,
    "",
    "w.start_date, w.due_date",
    "v.date_value",
    "",
    " COLLATE BINARY"
);
