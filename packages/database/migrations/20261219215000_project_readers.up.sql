CREATE TABLE project_readers (
  owner_id   uuid NOT NULL,
  project_id uuid NOT NULL,
  reader_id  uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  PRIMARY KEY (owner_id, project_id, reader_id),
  CHECK (owner_id <> reader_id),
  FOREIGN KEY (owner_id, project_id) REFERENCES projects (owner_id, id) ON DELETE CASCADE
);

CREATE INDEX project_readers_recipient_idx ON project_readers (reader_id, project_id);

-- Existing deployments may already grant the readonly role SELECT on new tables
-- through default privileges. Apply the same restriction as the readonly registry.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE project_readers FROM readonly;
    GRANT SELECT (project_id) ON TABLE project_readers TO readonly;
  END IF;
END
$$;
