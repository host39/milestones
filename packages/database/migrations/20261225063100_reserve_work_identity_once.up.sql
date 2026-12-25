-- Private app links use their task ID as a lookup key and do not allocate another planning ID.
CREATE OR REPLACE FUNCTION reservation_kind(text) RETURNS text LANGUAGE sql IMMUTABLE STRICT AS $$
  SELECT CASE $1
    WHEN 'task'          THEN 'work'
    WHEN 'subtask'       THEN 'work'
    WHEN 'project_field' THEN 'field'
    WHEN 'project_view'  THEN 'view'
    WHEN 'work_links'    THEN NULL
    WHEN 'comment'       THEN NULL
    WHEN 'status_update' THEN NULL
    WHEN 'activity'      THEN NULL
    WHEN 'chat'          THEN NULL
    WHEN 'inbox'         THEN NULL
    ELSE $1 END
$$;
