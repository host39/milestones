use crate::repositories::work_scope::live_target;

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, 'attachment', $3, $3)";
pub(crate) const INSERT: &str =
    "INSERT INTO attachments (id, owner_id, project_id, work_id, file_name, media_type,
                              byte_size, file_id, goal_id, work_kind)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)";
pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET updated_at = $1, deleted_at = $2, revision = revision + 1
     WHERE owner_id = $3 AND id = $4 AND kind = 'attachment' AND deleted_at IS NULL
       AND revision = $5 AND created_at = $6 AND updated_at <= $1";
pub(crate) const UPDATE: &str =
    "UPDATE attachments SET file_name = $5, media_type = $6, byte_size = $7
     WHERE id = $1 AND owner_id = $2 AND file_id = $8
       AND ((project_id = $3 AND work_id = $4 AND work_kind = $10) OR goal_id = $9)";

macro_rules! scope {
    () => {
        " FROM attachments a JOIN records r USING (owner_id, id, kind)
          WHERE a.owner_id = $1 AND ((a.project_id = $2 AND a.work_id = $4) OR a.goal_id = $5)
            AND r.deleted_at IS NULL "
    };
}

macro_rules! live_parent {
    () => {
        concat!(
            "(EXISTS (SELECT 1 FROM records WHERE owner_id = $1 AND id = $5
                AND kind = 'goal' AND deleted_at IS NULL) OR ",
            live_target!(),
            ") "
        )
    };
}

macro_rules! select_attachments {
    () => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                 a.file_name, a.media_type, a.byte_size, a.file_id",
            scope!(),
            "AND ",
            live_parent!()
        )
    };
}

pub(crate) const GET: &str = concat!(select_attachments!(), "AND a.id = $6");
pub(crate) const LIST: &str = concat!(select_attachments!(), "ORDER BY a.id LIMIT $6 OFFSET $7");
pub(crate) const COUNT: &str = concat!("SELECT COUNT(*)", scope!(), "HAVING ", live_parent!());

// A null target selects the goal or whole project. Otherwise include the target and any leaves.
macro_rules! affected {
    () => {
        "SELECT a.id FROM attachments a
         WHERE a.owner_id = $1 AND (
           (a.goal_id = $2 AND $3::uuid IS NULL)
           OR (a.project_id = $2 AND ($3 IS NULL OR a.work_id = $3 OR a.work_id IN (
             SELECT id FROM work_items WHERE owner_id = $1 AND project_id = $2 AND parent_id = $3
           ))))"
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
