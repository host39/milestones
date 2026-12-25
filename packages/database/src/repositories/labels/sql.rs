use crate::repositories::work_scope::live_target;

pub(crate) const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES ($1, $2, $3, $4, $4)";
pub(crate) const SAVE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
     WHERE owner_id = $3 AND id = $4 AND kind = $5 AND deleted_at IS NULL
       AND revision = $6 AND created_at = $7 AND updated_at <= $1";

pub(crate) const INSERT: &str = "INSERT INTO labels (id, owner_id, project_id, name, color, description) VALUES ($1, $2, $3, $4, $5, $6)";
pub(crate) const UPDATE: &str = "UPDATE labels SET name = $4, color = $5, description = $6
     WHERE id = $1 AND owner_id = $2 AND project_id IS NOT DISTINCT FROM $3";

macro_rules! labels {
    () => {
        "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                l.name, l.color, l.description, l.project_id, l.label_links"
    };
}

macro_rules! filter {
    () => {
        " FROM labels l JOIN records r USING (owner_id, id, kind)
          WHERE l.owner_id = $1 AND r.deleted_at IS NULL "
    };
    (page) => {
        concat!(
            filter!(),
            "AND (l.project_id IS NOT DISTINCT FROM $2 OR ($3 AND l.project_id IS NULL))
             AND (NOT $4 OR EXISTS (
               SELECT 1 FROM label_assignments a
               JOIN records w ON w.owner_id = a.owner_id AND w.id = a.work_id AND w.kind = a.work_kind
               WHERE a.owner_id = l.owner_id AND a.project_id = $2 AND a.label_id = l.id
                 AND a.active AND w.deleted_at IS NULL)) "
        )
    };
}

macro_rules! valid_scope {
    () => {
        "($2 IS NULL OR EXISTS (SELECT 1 FROM projects p JOIN records pr USING (owner_id, id, kind)
         WHERE p.owner_id = $1 AND p.id = $2 AND pr.deleted_at IS NULL)) "
    };
}

pub(crate) const GET: &str = concat!(
    labels!(),
    filter!(),
    "AND l.id = $2 AND (l.project_id IS NULL OR EXISTS (
        SELECT 1 FROM records p WHERE p.owner_id = $1 AND p.id = l.project_id AND p.deleted_at IS NULL))");
pub(crate) const LIST: &str = concat!(
    labels!(),
    filter!(page),
    "AND ",
    valid_scope!(),
    "ORDER BY l.id LIMIT $5 OFFSET $6"
);
pub(crate) const COUNT: &str = concat!("SELECT COUNT(*)", filter!(page), "HAVING ", valid_scope!());

pub(crate) const ASSIGN: &str =
    "INSERT INTO label_assignments (id, owner_id, label_id, project_id, work_id, work_kind)
     VALUES ($1, $2, $3, $4, $5, $6)
     ON CONFLICT (owner_id, work_id, label_id) WHERE active DO NOTHING";

macro_rules! assignments {
    () => {
        " FROM label_assignments a JOIN records r USING (owner_id, id, kind)
          WHERE a.owner_id = $1 AND a.project_id = $2 AND a.work_id = $4
            AND a.active AND r.deleted_at IS NULL "
    };
}

pub(crate) const ASSIGNMENTS: &str = concat!(
    "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, a.label_id",
    assignments!(),
    "AND ",
    live_target!(),
    "ORDER BY a.id LIMIT $5 OFFSET $6"
);
pub(crate) const LINK_COUNT: &str =
    concat!("SELECT COUNT(*)", assignments!(), "HAVING ", live_target!());

// Membership is immutable. Read the label ID first and lock the label before the assignment.
pub(crate) const LINK_LABEL: &str =
    "SELECT label_id FROM label_assignments WHERE owner_id = $1 AND project_id = $2
       AND work_id = $3 AND id = $4 AND active";

pub(crate) const PROJECT_LABELS: &str =
    "SELECT COUNT(*) FROM records r JOIN labels l USING (owner_id, id, kind)
     WHERE l.owner_id = $1 AND l.project_id = $2 AND r.deleted_at IS NULL";
pub(crate) const DELETE_LABELS: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $3, deleted_at = $3
     WHERE owner_id = $1 AND kind = 'label' AND deleted_at IS NULL
       AND updated_at <= $3 AND revision < 9223372036854775807
       AND id IN (SELECT id FROM labels WHERE owner_id = $1 AND project_id = $2)";

// A label removal spans projects. A hierarchy deletion spans labels. Lock the
// intersection by assignment ID before counting to serialize overlapping removals.
macro_rules! affected {
    () => {
        " FROM label_assignments a
          JOIN work_items w ON w.id = a.work_id AND w.owner_id = a.owner_id AND w.project_id = a.project_id
          WHERE a.owner_id = $1 AND a.active
            AND ((a.project_id = $2 AND (a.work_id = $3 OR w.parent_id = $3 OR $3 IS NULL))
                 OR a.label_id = $4) "
    };
}
pub(crate) use affected;

pub(crate) const DELETE_LINKS: &str = concat!(
    "UPDATE records SET revision = revision + 1, updated_at = $5, deleted_at = $5
     WHERE owner_id = $1 AND kind = 'label_assignment' AND deleted_at IS NULL
       AND updated_at <= $5 AND revision < 9223372036854775807
       AND id IN (SELECT a.id",
    affected!(),
    ")"
);
