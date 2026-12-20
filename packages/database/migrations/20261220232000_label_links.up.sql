ALTER TABLE labels ADD COLUMN label_links jsonb NOT NULL DEFAULT '[]'::jsonb
  CHECK (jsonb_typeof(label_links) = 'array' AND jsonb_array_length(label_links) <= 32);

-- Preserve existing reporting columns without exposing peer servers or record IDs.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    IF has_table_privilege('readonly', 'public.labels', 'SELECT') THEN
      REVOKE SELECT ON TABLE labels FROM readonly;
      GRANT SELECT (color, id, owner_id, project_id, kind, name, description) ON TABLE labels TO readonly;
    END IF;
  END IF;
END
$$;
