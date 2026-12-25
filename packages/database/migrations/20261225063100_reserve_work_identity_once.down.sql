CREATE OR REPLACE FUNCTION reservation_kind(text) RETURNS text LANGUAGE sql IMMUTABLE STRICT AS $$
  SELECT CASE $1
    WHEN 'task'          THEN 'work'
    WHEN 'subtask'       THEN 'work'
    WHEN 'project_field' THEN 'field'
    WHEN 'project_view'  THEN 'view'
    WHEN 'comment'       THEN NULL
    WHEN 'status_update' THEN NULL
    WHEN 'activity'      THEN NULL
    WHEN 'chat'          THEN NULL
    WHEN 'inbox'         THEN NULL
    ELSE $1 END
$$;
