-- Keep this private preference with the stable identity, including through
-- replacement of a planning backup that contains the same project.
CREATE TABLE assistant_project_preferences (
  owner_id     uuid    NOT NULL,
  project_id   uuid    NOT NULL,
  project_kind text    NOT NULL DEFAULT 'project' CHECK (project_kind = 'project'),
  excluded     boolean NOT NULL,
  PRIMARY KEY (owner_id, project_id),
  FOREIGN KEY (owner_id, project_id, project_kind) REFERENCES records (owner_id, id, kind) ON DELETE CASCADE
);

DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE assistant_project_preferences FROM readonly;
  END IF;
END
$$;
