CREATE TABLE taskies_recurrence (
  owner_id uuid NOT NULL,
  work_id uuid NOT NULL,
  kind text NOT NULL CHECK (kind IN ('task', 'subtask')),
  server text NOT NULL CHECK (octet_length(server) BETWEEN 1 AND 2048),
  remote_id text NOT NULL CHECK (char_length(remote_id) BETWEEN 1 AND 200),
  version bigint NOT NULL CHECK (version BETWEEN 1 AND 4294967295),
  summary jsonb NOT NULL,
  PRIMARY KEY (owner_id, work_id, server, remote_id),
  FOREIGN KEY (owner_id, work_id, kind) REFERENCES records(owner_id, id, kind) ON DELETE CASCADE
);

-- Existing installations can grant readonly SELECT on newly created tables.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE taskies_recurrence FROM readonly;
  END IF;
END
$$;
