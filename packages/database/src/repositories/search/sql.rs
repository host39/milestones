// Each branch supplies one (prefix, document) match from the native index.
pub(super) const SELECT: &str = "SELECT d.owner_id, d.id, d.kind, d.weight, ";
pub(super) const POSTGRES: &str = " AS term FROM search_documents d
    WHERE d.words @@ CAST(";
pub(super) const SQLITE: &str = " AS term FROM search_index
    JOIN search_documents d ON d.doc_id = search_index.rowid
    WHERE search_index MATCH ";

// Project-local labels follow the assignment's project. The work foreign key
// also includes that project, the owner and the task kind. CROSS JOIN keeps
// SQLite probing the assignment index by matching label instead of scanning it.
pub(super) const SCORES: &str = "), candidates AS (
    SELECT owner_id, id, kind, term, weight FROM matched WHERE kind <> 'label'
    UNION ALL
    SELECT a.owner_id, a.work_id, a.work_kind, m.term, m.weight
    FROM matched m
    JOIN labels l USING (owner_id, id, kind)
    JOIN records lr USING (owner_id, id, kind)
    CROSS JOIN label_assignments a
    JOIN records ar ON ar.owner_id = a.owner_id AND ar.id = a.id AND ar.kind = a.kind
    WHERE m.kind = 'label' AND a.owner_id = m.owner_id AND a.label_id = m.id
      AND a.active AND a.work_kind = 'task' AND (l.project_id IS NULL OR l.project_id = a.project_id)
      AND lr.deleted_at IS NULL AND ar.deleted_at IS NULL
), best AS (
    SELECT owner_id, id, kind, term, MAX(weight) AS weight
    FROM candidates GROUP BY owner_id, id, kind, term
), scored AS (
    SELECT owner_id, id, kind, SUM(weight) AS score
    FROM best GROUP BY owner_id, id, kind HAVING COUNT(*) = ";

// One statement gives the total and page the same snapshot. The left join
// retains the total even for an offset beyond the last item.
pub(super) const RESULTS: &str = "), live AS (
    SELECT s.owner_id, s.id, s.kind, s.score, r.revision
    FROM scored s JOIN records r USING (owner_id, id, kind)
    WHERE r.deleted_at IS NULL
), results AS (
    SELECT s.id, s.score, s.revision, 3 AS kind_order, w.title, w.project_id
    FROM live s JOIN work_items w USING (owner_id, id, kind)
    JOIN projects p ON p.owner_id = w.owner_id AND p.id = w.project_id
    JOIN records pr ON pr.owner_id = p.owner_id AND pr.id = p.id AND pr.kind = p.kind
    WHERE w.kind = 'task' AND NOT p.archived AND pr.deleted_at IS NULL
    UNION ALL
    SELECT s.id, s.score, s.revision, 2, p.title, NULL
    FROM live s JOIN projects p USING (owner_id, id, kind)
    WHERE NOT p.archived
    UNION ALL
    SELECT s.id, s.score, s.revision, 1, g.title, NULL
    FROM live s JOIN goals g USING (owner_id, id, kind)
), page AS (
    SELECT * FROM results ORDER BY score DESC, kind_order, id LIMIT ";

pub(super) const PAGE: &str = ")
    SELECT totals.total, page.id, page.title, page.revision, page.kind_order, page.project_id
    FROM (SELECT COUNT(*) AS total FROM results) totals LEFT JOIN page ON TRUE
    ORDER BY page.score DESC, page.kind_order, page.id";
