// An update can move an edge between projects. Include its old endpoints so
// neither cascade can select that edge while it is being redirected.
macro_rules! projects {
    () => {
        "WITH previous(id) AS (
             SELECT blocker_id FROM dependencies WHERE owner_id = $1 AND id = $4 AND active
             UNION ALL
             SELECT blocked_id FROM dependencies WHERE owner_id = $1 AND id = $4 AND active
         )
         SELECT r.id FROM projects p JOIN records r USING (owner_id, id, kind)
         WHERE r.owner_id = $1 AND r.deleted_at IS NULL
           AND (r.id IN ($2, $3) OR r.id IN (
                SELECT COALESCE(w.project_id, previous.id) FROM previous
                LEFT JOIN work_items w ON w.owner_id = $1 AND w.id = previous.id))
         ORDER BY r.id "
    };
}
pub(crate) use projects;

macro_rules! live {
    () => {
        " FROM dependencies d JOIN records r USING (owner_id, id, kind)
          JOIN records src ON src.owner_id = d.owner_id AND src.id = d.blocker_id
          JOIN records dst ON dst.owner_id = d.owner_id AND dst.id = d.blocked_id
          WHERE d.owner_id = $1 AND d.active AND r.deleted_at IS NULL
            AND src.deleted_at IS NULL AND dst.deleted_at IS NULL "
    };
}

macro_rules! edge_columns {
    () => {
        "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                d.blocker_id, d.blocker_kind, d.blocked_id, d.blocked_kind"
    };
}

macro_rules! edges {
    () => {
        concat!(edge_columns!(), live!())
    };
}

pub(crate) const GET: &str = concat!(edges!(), "AND r.id = $2");
pub(crate) const GRAPH: &str = edges!();
pub(crate) const LIST: &str = concat!(edges!(), "ORDER BY r.id LIMIT $2 OFFSET $3");
pub(crate) const COUNT: &str = concat!("SELECT COUNT(*)", live!());

pub(crate) const LIVE_PROJECT: &str = "SELECT EXISTS (
    SELECT 1 FROM projects p JOIN records r USING (owner_id, id, kind)
    WHERE p.owner_id = $1 AND p.id = $2 AND r.deleted_at IS NULL)";

macro_rules! project_tasks {
    ($edges:literal, $source_join:literal) => {
        concat!(
            " FROM work_items dst ", $edges, $source_join,
            " work_items src ON src.owner_id = d.owner_id AND src.project_id = dst.project_id
              AND src.id = d.blocker_id AND src.kind = d.blocker_kind
          JOIN records r ON r.owner_id = d.owner_id AND r.id = d.id AND r.kind = d.kind
          JOIN records blocker ON blocker.owner_id = src.owner_id AND blocker.id = src.id AND blocker.kind = src.kind
          JOIN records blocked ON blocked.owner_id = dst.owner_id AND blocked.id = dst.id AND blocked.kind = dst.kind
          WHERE dst.owner_id = $1 AND dst.project_id = $2 AND dst.parent_id IS NULL
            AND dst.kind = 'task' AND src.kind = 'task'
            AND r.deleted_at IS NULL AND blocker.deleted_at IS NULL AND blocked.deleted_at IS NULL "
        )
    };
}

macro_rules! project_task_pages {
    ($count:ident, $list:ident, $edges:literal, $source_join:literal) => {
        pub(crate) const $count: &str =
            concat!("SELECT COUNT(*)", project_tasks!($edges, $source_join));
        pub(crate) const $list: &str = concat!(
            edge_columns!(),
            project_tasks!($edges, $source_join),
            "ORDER BY r.id LIMIT $3 OFFSET $4"
        );
    };
}

// Correlate the edge lookup to each task in the selected project. OFFSET 0
// preserves the lookup boundary in PostgreSQL; CROSS JOIN fixes SQLite's order.
project_task_pages!(
    PROJECT_TASK_COUNT_PG,
    PROJECT_TASK_LIST_PG,
    "JOIN LATERAL (SELECT e.* FROM dependencies e WHERE e.owner_id = dst.owner_id
        AND e.blocked_id = dst.id AND e.blocked_kind = dst.kind AND e.active OFFSET 0) d ON TRUE ",
    "JOIN"
);
project_task_pages!(
    PROJECT_TASK_COUNT_SQLITE,
    PROJECT_TASK_LIST_SQLITE,
    "CROSS JOIN dependencies d ON d.owner_id = dst.owner_id AND d.blocked_id = dst.id
        AND d.blocked_kind = dst.kind AND d.active ",
    "CROSS JOIN"
);

macro_rules! dated_edges {
    () => {
        concat!(
            "WITH live_edges AS (", edges!(), "), dates AS (
             SELECT e.*, COALESCE(bp.end_date, bw.due_date) AS blocker_finish,
                    COALESCE(dp.start_date, dw.start_date) AS blocked_start
             FROM live_edges e
             LEFT JOIN projects bp ON bp.owner_id = e.owner_id AND bp.id = e.blocker_id AND e.blocker_kind = 'project'
             LEFT JOIN work_items bw ON bw.owner_id = e.owner_id AND bw.id = e.blocker_id AND bw.kind = e.blocker_kind
             LEFT JOIN projects dp ON dp.owner_id = e.owner_id AND dp.id = e.blocked_id AND e.blocked_kind = 'project'
             LEFT JOIN work_items dw ON dw.owner_id = e.owner_id AND dw.id = e.blocked_id AND dw.kind = e.blocked_kind
             WHERE e.blocked_kind IN ('project', 'task')) "
        )
    };
}

pub(crate) const WARNINGS_COUNT: &str = concat!(
    dated_edges!(),
    "SELECT COUNT(*) FROM dates WHERE blocked_start < blocker_finish"
);

macro_rules! warnings {
    ($dates:literal) => {
        concat!(
            dated_edges!(),
            "SELECT id, owner_id, created_at, updated_at, revision,
                blocker_id, blocker_kind, blocked_id, blocked_kind, ",
            $dates,
            " FROM dates WHERE blocked_start < blocker_finish ORDER BY id LIMIT $2 OFFSET $3"
        )
    };
}
pub(crate) const WARNINGS_PG: &str = warnings!(
    "to_char(blocker_finish,'YYYY-MM-DD') AS blocker_finish, to_char(blocked_start,'YYYY-MM-DD') AS blocked_start"
);
pub(crate) const WARNINGS_SQLITE: &str = warnings!("blocker_finish, blocked_start");

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (owner_id, id, kind, created_at, updated_at)
     VALUES ($1, $2, 'dependency', $3, $3)";
pub(crate) const ADVANCE: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $4, deleted_at = $5
     WHERE owner_id = $1 AND id = $2 AND kind = 'dependency' AND deleted_at IS NULL
       AND revision = $3 AND updated_at <= $4";

pub(crate) const INSERT: &str =
    "INSERT INTO dependencies (owner_id, id, blocker_id, blocker_kind, blocked_id, blocked_kind)
     VALUES ($1, $2, $3, $4, $5, $6)";
pub(crate) const UPDATE: &str =
    "UPDATE dependencies SET blocker_id = $3, blocker_kind = $4, blocked_id = $5, blocked_kind = $6
     WHERE owner_id = $1 AND id = $2 AND active";

// The deleted item plus all of its descendants. Include both directions and
// count an internal edge once, even if both of its endpoints are removed.
macro_rules! incident {
    () => {
        "WITH removed(id) AS (
            SELECT id FROM records WHERE owner_id = $1 AND id = $2
            UNION ALL
            SELECT id FROM work_items WHERE owner_id = $1 AND project_id = $3
              AND (project_id = $2 OR parent_id = $2)
         )
         SELECT id FROM dependencies WHERE owner_id = $1 AND active
           AND (blocker_id IN (SELECT id FROM removed) OR blocked_id IN (SELECT id FROM removed))"
    };
}
pub(crate) use incident;

pub(crate) const CASCADE: &str = concat!(
    "UPDATE records SET revision = revision + 1, updated_at = $4, deleted_at = $4
     WHERE owner_id = $1 AND kind = 'dependency' AND deleted_at IS NULL
       AND updated_at <= $4 AND revision < 9223372036854775807
       AND id IN (",
    incident!(),
    ")"
);
