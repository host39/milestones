pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, 'attachment', $3, $3)";
pub(crate) const INSERT:&str =
    "INSERT INTO attachments (id, owner_id, project_id, work_id, file_name, media_type, byte_size, work_kind)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";
pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET updated_at = $1, deleted_at = $2, revision = revision + 1
     WHERE owner_id = $3 AND id = $4 AND kind = 'attachment' AND deleted_at IS NULL
       AND revision = $5 AND created_at = $6 AND updated_at <= $1";
pub(crate) const UPDATE: &str =
    "UPDATE attachments SET file_name = $5, media_type = $6, byte_size = $7
     WHERE id = $1 AND owner_id = $2 AND project_id = $3 AND work_id = $4";

macro_rules! live_target {
    () => {
        "EXISTS (
            SELECT 1 FROM work_items w JOIN records r USING (owner_id, id, kind)
            JOIN records p ON p.id = w.project_id AND p.owner_id = w.owner_id AND p.kind = 'project'
            WHERE w.owner_id = $1 AND w.project_id = $2 AND w.parent_id IS NOT DISTINCT FROM $3
              AND w.id = $4 AND r.deleted_at IS NULL AND p.deleted_at IS NULL
              AND ($3 IS NULL OR EXISTS (
                  SELECT 1 FROM records t WHERE t.owner_id = $1 AND t.id = $3
                    AND t.kind = 'task' AND t.deleted_at IS NULL))) "
    };
}

pub(crate) const TARGET: &str = concat!("SELECT ", live_target!());

macro_rules! scope {
    () => {
        " FROM attachments a JOIN records r USING (owner_id, id, kind)
          WHERE a.owner_id = $1 AND a.project_id = $2 AND a.work_id = $4 AND r.deleted_at IS NULL "
    };
}

macro_rules! select_attachments {
    () => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                 a.file_name, a.media_type, a.byte_size",
            scope!(),
            "AND ",
            live_target!()
        )
    };
}

pub(crate) const GET: &str = concat!(select_attachments!(), "AND a.id = $5");
pub(crate) const LIST: &str = concat!(select_attachments!(), "ORDER BY a.id LIMIT $5 OFFSET $6");
pub(crate) const COUNT: &str = concat!("SELECT COUNT(*)", scope!(), "HAVING ", live_target!());

// A null target selects the whole project. Otherwise include the target and any leaves.
macro_rules! affected {
    () => {
        "SELECT a.id FROM attachments a
         JOIN work_items w ON w.id = a.work_id AND w.owner_id = a.owner_id AND w.project_id = a.project_id
         WHERE a.owner_id = $1 AND a.project_id = $2
           AND (a.work_id = $3 OR w.parent_id = $3 OR $3 IS NULL)"
    };
}

pub(crate) const LIVE: &str = concat!(
    "SELECT COUNT(*) FROM records WHERE owner_id = $1 AND kind = 'attachment'
     AND deleted_at IS NULL AND id IN (",
    affected!(),
    ")"
);
pub(crate) const CASCADE: &str = concat!(
    "UPDATE records SET revision = revision + 1, updated_at = $4, deleted_at = $4
     WHERE owner_id = $1 AND kind = 'attachment' AND deleted_at IS NULL
       AND revision < 9223372036854775807 AND updated_at <= $4 AND id IN (",
    affected!(),
    ")"
);
