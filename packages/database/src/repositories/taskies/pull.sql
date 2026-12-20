-- Link edits advance the work record. Assignment edits advance their own
-- records, so additionally use the assignment position for the affected task.
WITH active_project AS (
  SELECT r.id FROM records r JOIN projects p USING (owner_id, id)
  WHERE r.owner_id = $1 AND r.id = $6::uuid AND r.kind = 'project'
    AND r.deleted_at IS NULL AND NOT p.archived
), project_members AS (
  SELECT id FROM active_project
  UNION ALL
  SELECT w.id FROM work_items w JOIN active_project p ON p.id = w.project_id
  WHERE w.owner_id = $1
), changed AS (
  SELECT c.id, c.kind, c.seq, r.updated_at
  FROM record_changes c JOIN records r USING (owner_id, id, kind)
  WHERE c.owner_id = $1 AND c.seq > $2
    AND c.kind IN ('project', 'task', 'subtask', 'label')
    AND (cardinality($5::uuid[]) = 0 OR c.id = ANY($5))
    AND NOT c.id = ANY($4::uuid[])
    AND (CASE WHEN $7::boolean THEN c.kind = 'label' AND r.deleted_at IS NULL
      AND EXISTS (SELECT 1 FROM active_project)
      AND EXISTS (SELECT 1 FROM labels l WHERE l.owner_id = c.owner_id AND l.id = c.id
        AND (l.project_id IS NULL OR l.project_id = $6::uuid))
      ELSE $6::uuid IS NULL OR c.id IN (SELECT id FROM project_members) END)
  UNION ALL
  SELECT a.work_id, a.work_kind, c.seq, r.updated_at
  FROM record_changes c
  JOIN label_assignments a USING (owner_id, id, kind)
  JOIN records r USING (owner_id, id, kind)
  WHERE c.owner_id = $1 AND c.seq > $2 AND c.kind = 'label_assignment'
    AND NOT $7::boolean
    AND (cardinality($5::uuid[]) = 0 OR a.work_id = ANY($5))
    AND NOT a.work_id = ANY($4::uuid[])
    AND ($6::uuid IS NULL OR a.work_id IN (SELECT id FROM project_members))
), page AS (
  SELECT id, kind, max(seq) AS seq, max(updated_at) AS changed_at
  FROM changed
  GROUP BY id, kind
  ORDER BY seq
  LIMIT $3
)
SELECT r.id, r.kind, page.seq, r.created_at, greatest(r.updated_at, page.changed_at) AS updated_at,
       r.deleted_at IS NOT NULL AS deleted, coalesce(p.title, w.title, l.name) AS title,
       p.archived, w.project_id, w.parent_id, w.description, to_char(w.start_date, 'YYYY-MM-DD') AS start_date,
       to_char(w.due_date, 'YYYY-MM-DD') AS due_date, w.priority, w.sort_order,
       CASE WHEN w.status = 'done' THEN coalesce(
         (SELECT max(a.occurred_at) FROM record_activity a
          WHERE a.owner_id = r.owner_id AND a.record_id = r.id AND a.status),
         r.created_at
       ) END AS completed_at,
       l.project_id AS label_project_id, coalesce(l.label_links, '[]') AS label_links,
       ARRAY(SELECT a.label_id
             FROM label_assignments a
             JOIN records label ON label.owner_id = a.owner_id AND label.id = a.label_id AND label.kind = 'label'
             WHERE a.owner_id = r.owner_id AND a.work_id = r.id
               AND a.active AND label.deleted_at IS NULL
             ORDER BY a.label_id) AS labels,
       coalesce((SELECT jsonb_agg(jsonb_build_array(l.app, l.server, l.remote_id) ORDER BY l.position)
                 FROM work_links l WHERE l.owner_id = r.owner_id AND l.work_id = r.id), '[]') AS links
FROM page
JOIN records r ON r.owner_id = $1 AND r.id = page.id AND r.kind = page.kind
LEFT JOIN projects p ON p.owner_id = r.owner_id AND p.id = r.id AND r.kind = 'project'
LEFT JOIN work_items w ON w.owner_id = r.owner_id AND w.id = r.id AND w.kind = r.kind
LEFT JOIN labels l ON l.owner_id = r.owner_id AND l.id = r.id AND r.kind = 'label'
ORDER BY page.seq
