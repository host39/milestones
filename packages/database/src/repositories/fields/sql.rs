macro_rules! live {
    () => {
        " FROM project_fields f JOIN records r USING (owner_id, id, kind)
          WHERE f.owner_id = $1 AND f.project_id = $2 AND r.deleted_at IS NULL "
    };
}

macro_rules! parent {
    () => {
        " EXISTS (SELECT 1 FROM records p WHERE p.owner_id = $1 AND p.id = $2
          AND p.kind = 'project' AND p.deleted_at IS NULL) "
    };
}

macro_rules! select {
    () => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                    f.project_id, f.title, f.field_type, f.unit, f.sort_order ",
            live!(),
            "AND",
            parent!()
        )
    };
}

pub(crate) const GET: &str = concat!(select!(), "AND f.id = $3");
pub(crate) const LIST: &str = concat!(select!(), "ORDER BY f.sort_order, f.id LIMIT $3 OFFSET $4");
pub(crate) const TOTAL: &str = concat!("SELECT COUNT(*)", live!(), "HAVING", parent!());
pub(crate) const STATS: &str = concat!("SELECT COUNT(*), MAX(f.sort_order)", live!());

macro_rules! participants {
    () => {
        " FROM task_field_values v JOIN records r
            ON r.owner_id = v.owner_id AND r.id = v.task_id AND r.kind = v.task_kind
          WHERE v.owner_id = $1 AND v.project_id = $2 AND v.field_id = $3 "
    };
}

pub(crate) const VALUE_COUNTS: &str = concat!(
    "SELECT COUNT(*) FILTER (WHERE r.deleted_at IS NULL), COUNT(*)",
    participants!()
);

pub(crate) const CONVERSION_TASKS: &str = concat!(
    "SELECT r.id, r.revision",
    participants!(),
    "AND r.deleted_at IS NULL"
);

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, 'project_field', $3, $3)";

pub(crate) const INSERT: &str =
    "INSERT INTO project_fields (id, owner_id, project_id, title, sort_order, field_type, unit)
     VALUES ($1, $2, $3, $4, $5, $6, $7)";

pub(crate) const VIEW_REFERENCE: &str =
    "SELECT EXISTS (SELECT 1 FROM project_views v JOIN records r USING (owner_id, id, kind)
      WHERE v.owner_id = $1 AND v.project_id = $2 AND $3 IN (v.board_column_field_id, v.roadmap_start_field_id, v.roadmap_end_field_id)
        AND r.deleted_at IS NULL)
    OR EXISTS (SELECT 1 FROM view_visible_fields s JOIN records r
        ON r.owner_id=s.owner_id AND r.id=s.view_id AND r.kind='project_view'
        WHERE s.owner_id=$1 AND s.project_id=$2 AND s.field_id=$3 AND r.deleted_at IS NULL)";

// Look up candidate references case-insensitively before parsing them.
pub(crate) const FILTER_CANDIDATES: &str =
    "SELECT v.task_filter, r.updated_at FROM project_views v JOIN records r USING(owner_id, id, kind)
     WHERE v.owner_id = $1 AND v.project_id = $2 AND r.deleted_at IS NULL
       AND lower(v.task_filter) LIKE $3";

pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = 'project_field' AND deleted_at IS NULL
       AND revision = $5 AND updated_at <= $1";

pub(crate) const UPDATE: &str = "UPDATE project_fields SET title = $4, sort_order = $5, unit = $6
     WHERE id = $1 AND owner_id = $2 AND project_id = $3";

pub(crate) const ADVANCE: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
     WHERE owner_id = $2 AND id = $3 AND kind = 'project' AND deleted_at IS NULL
       AND revision = $4 AND updated_at <= $1 AND revision < 9223372036854775807";

macro_rules! value {
    ($date:literal) => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, f.field_type,
                    v.text_value, v.number_value, v.option_id, v.iteration_id, ", $date, " AS date_value
             FROM work_items w JOIN records r USING (owner_id, id, kind)
             JOIN records p ON p.id = w.project_id AND p.owner_id = w.owner_id AND p.kind = 'project'
             JOIN project_fields f ON f.owner_id = w.owner_id AND f.project_id = w.project_id AND f.id = $4
             JOIN records fr ON fr.owner_id = f.owner_id AND fr.id = f.id AND fr.kind = f.kind
             LEFT JOIN task_field_values v ON v.owner_id = w.owner_id AND v.project_id = w.project_id
                  AND v.task_id = w.id AND v.field_id = f.id
             WHERE w.owner_id = $1 AND w.project_id = $2 AND w.id = $3 AND w.kind = 'task'
               AND r.deleted_at IS NULL AND p.deleted_at IS NULL AND fr.deleted_at IS NULL "
        )
    };
}

macro_rules! value_queries {
    ($name:ident,$date:literal,$bind:literal,$lock:literal) => {
        impl $name {
            pub(crate) const VALUE: &'static str = value!($date);
            pub(crate) const LOCK_VALUE: &'static str = concat!(value!($date),$lock);
            pub(crate) const SET_VALUE: &'static str = concat!(
                "INSERT INTO task_field_values
                    (owner_id,project_id,task_id,field_id,field_type,text_value,number_value,date_value,option_id,iteration_id)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,", $bind, ",$9,$10)
                 ON CONFLICT (owner_id,project_id,task_id,field_id) DO UPDATE SET
                    text_value = excluded.text_value, number_value = excluded.number_value,
                    date_value = excluded.date_value, option_id = excluded.option_id, iteration_id = excluded.iteration_id"
            );
        }
    };
}

use crate::repositories::{PgFieldRepository, SqliteFieldRepository};

value_queries!(
    PgFieldRepository,
    "to_char(v.date_value,'YYYY-MM-DD')",
    "$8::text::date",
    "FOR UPDATE OF r"
);
value_queries!(SqliteFieldRepository, "v.date_value", "$8", "");

pub(crate) const CLEAR_VALUE: &str = "DELETE FROM task_field_values WHERE owner_id = $1 AND project_id = $2 AND task_id = $3 AND field_id = $4";

pub(crate) const ADVANCE_TASK: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
     WHERE owner_id = $2 AND id = $3 AND kind = 'task' AND deleted_at IS NULL
       AND revision = $4 AND updated_at <= $1 AND revision < 9223372036854775807";

pub(crate) const MEMBERSHIP_ACTIVITY: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, fields)
     VALUES ($1, $2, 'project', $1, $3, $4, TRUE)";

pub(crate) const VALUE_ACTIVITY: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at,
        start_date, end_date, custom_fields)
     VALUES ($1, $2, 'task', $1, $3, $4, $5, $6, $7)";

pub(crate) const BOARD_OPTIONS: &str = "SELECT id, name, color, description, FALSE AS in_use
     FROM project_field_options WHERE owner_id = $1 AND project_id = $2 AND field_id = $3
       AND sort_order IS NOT NULL ORDER BY sort_order";

pub(crate) const OPTIONS: &str = "SELECT o.id, o.name, o.color, o.description,
        EXISTS (SELECT 1 FROM task_field_values v
            JOIN records r ON r.owner_id = v.owner_id AND r.id = v.task_id AND r.kind = 'task'
            WHERE v.owner_id = o.owner_id AND v.project_id = o.project_id
              AND v.field_id = o.field_id AND v.option_id = o.id AND r.deleted_at IS NULL) AS in_use
     FROM project_field_options o WHERE owner_id = $1 AND project_id = $2 AND field_id = $3
       AND sort_order IS NOT NULL ORDER BY sort_order";

pub(crate) const OPTION: &str =
    "SELECT EXISTS (SELECT 1 FROM project_field_options
     WHERE owner_id = $1 AND project_id = $2 AND field_id = $3 AND id = $4 AND sort_order IS NOT NULL)";

// Vacate positions before assigning the full new order, including arbitrary swaps.
pub(crate) const RETIRE: &str = "UPDATE project_field_options SET sort_order = NULL
     WHERE owner_id = $1 AND project_id = $2 AND field_id = $3 AND sort_order IS NOT NULL";

pub(crate) const INSERT_OPTIONS: &str = "INSERT INTO project_field_options (owner_id,project_id,field_id,id,sort_order,name,color,description) ";

pub(crate) const UPDATE_OPTIONS: &str =
    " ON CONFLICT (owner_id,project_id,field_id,id) DO UPDATE SET
        sort_order = excluded.sort_order, name = excluded.name,
        color = excluded.color, description = excluded.description";

pub(crate) const PRUNE: &str = "DELETE FROM project_field_options
     WHERE owner_id = $1 AND project_id = $2 AND field_id = $3 AND sort_order IS NULL
       AND NOT EXISTS (SELECT 1 FROM task_field_values v
          WHERE v.owner_id = $1 AND v.project_id = $2 AND v.field_id = $3
            AND v.option_id = project_field_options.id)";

pub(crate) const ITERATION: &str = "SELECT EXISTS (SELECT 1 FROM project_field_iterations
     WHERE owner_id = $1 AND project_id = $2 AND field_id = $3 AND id = $4)";

pub(crate) const INSERT_ITERATIONS: &str =
    "INSERT INTO project_field_iterations
        (owner_id, project_id, field_id, id, ordinal, duration_days, first_date, last_date, previous_end) ";

macro_rules! iteration_queries {
    ($name:ident,$dates:literal,$cast:literal) => {
        impl $name {
            pub(crate) const ITERATION_PAIR: &'static str = concat!(
                "SELECT id, ordinal, duration_days, name, ", $dates,
                " FROM project_field_iterations
                  WHERE owner_id = $1 AND project_id = $2 AND field_id = $3
                    AND ordinal >= (SELECT ordinal FROM project_field_iterations
                        WHERE owner_id = $1 AND project_id = $2 AND field_id = $3 AND id = $4)
                  ORDER BY ordinal LIMIT 2"
            );
            // The immediate foreign key requires both ends of the link to change in one statement.
            pub(crate) const UPDATE_ITERATION: &'static str = concat!(
                "UPDATE project_field_iterations SET
                    name = CASE WHEN id = $4 THEN $5 ELSE name END,
                    duration_days = CASE WHEN id = $4 THEN $6 ELSE duration_days END,
                    last_date = CASE WHEN id = $4 THEN $7", $cast, " ELSE last_date END,
                    previous_end = CASE WHEN id = $4 THEN previous_end ELSE $7", $cast, " END
                  WHERE owner_id = $1 AND project_id = $2 AND field_id = $3 AND id IN ($4, $8)"
            );
            pub(crate) const DATE_CAST: &'static str = $cast;
            pub(crate) const ITERATIONS: &'static str = concat!(
                "SELECT id, ordinal, duration_days, name, ",$dates,
                " FROM project_field_iterations WHERE owner_id = $1 AND project_id = $2 AND field_id = $3
                  ORDER BY ordinal LIMIT $4 OFFSET $5"
            );
            pub(crate) const LAST_ITERATION: &'static str = concat!(
                "SELECT id, ordinal, duration_days, name, ",$dates,
                " FROM project_field_iterations WHERE owner_id = $1 AND project_id = $2 AND field_id = $3
                  ORDER BY ordinal DESC LIMIT 1"
            );
        }
    };
}

iteration_queries!(
    PgFieldRepository,
    "to_char(first_date,'YYYY-MM-DD') AS first_date, to_char(last_date,'YYYY-MM-DD') AS last_date",
    "::text::date"
);
iteration_queries!(SqliteFieldRepository, "first_date, last_date", "");
