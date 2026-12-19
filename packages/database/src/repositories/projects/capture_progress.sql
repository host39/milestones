WITH clock AS (
  SELECT (statement_timestamp() AT TIME ZONE 'UTC')::date AS day
), retired AS (
  DELETE FROM project_progress_samples s USING clock
  WHERE s.day < clock.day - 365
), pending AS (
  SELECT p.owner_id, p.id AS project_id, clock.day
  FROM projects p JOIN records r USING (owner_id, id, kind) CROSS JOIN clock
  WHERE r.deleted_at IS NULL
    AND NOT EXISTS (
      SELECT 1 FROM project_progress_samples s
      WHERE s.owner_id = p.owner_id AND s.project_id = p.id AND s.day = clock.day
    )
)
INSERT INTO project_progress_samples (owner_id, project_id, day, total, done)
SELECT pending.owner_id, pending.project_id, pending.day,
       count(live.id), count(live.id) FILTER (WHERE w.status = 'done')
FROM pending
LEFT JOIN work_items w ON w.owner_id = pending.owner_id
  AND w.project_id = pending.project_id AND w.parent_id IS NULL
LEFT JOIN records live ON live.owner_id = w.owner_id
  AND live.id = w.id AND live.kind = w.kind AND live.deleted_at IS NULL
GROUP BY pending.owner_id, pending.project_id, pending.day
ON CONFLICT (owner_id, project_id, day) DO NOTHING;
