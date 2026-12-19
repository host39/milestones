SELECT to_char(s.day, 'YYYY-MM-DD'), s.done, s.total
FROM projects p
JOIN records r USING (owner_id, id, kind)
LEFT JOIN project_progress_samples s ON s.owner_id = p.owner_id AND s.project_id = p.id
  AND s.day BETWEEN (statement_timestamp() AT TIME ZONE 'UTC')::date - 365
                AND (statement_timestamp() AT TIME ZONE 'UTC')::date
WHERE p.owner_id = $1 AND p.id = $2 AND r.deleted_at IS NULL
ORDER BY s.day
LIMIT 366;
