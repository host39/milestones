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

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
     VALUES ($1, $2, 'project_field', $3, $3)";

pub(crate) const INSERT: &str =
    "INSERT INTO project_fields (id, owner_id, project_id, title, sort_order, field_type, unit)
     VALUES ($1, $2, $3, $4, $5, $6, $7)";

pub(crate) const UPDATE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = 'project_field' AND deleted_at IS NULL
       AND revision = $5 AND updated_at <= $1";

pub(crate) const UPDATE: &str = "UPDATE project_fields SET title = $4, sort_order = $5, unit = $6
     WHERE id = $1 AND owner_id = $2 AND project_id = $3";

pub(crate) const ADVANCE: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
     WHERE owner_id = $2 AND id = $3 AND kind = 'project' AND deleted_at IS NULL
       AND revision = $4 AND updated_at <= $1 AND revision < 9223372036854775807";
