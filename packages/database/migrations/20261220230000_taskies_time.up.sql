CREATE TABLE taskies_time (
  owner_id uuid NOT NULL,
  work_id uuid NOT NULL,
  kind text NOT NULL CHECK (kind IN ('task', 'subtask')),
  server text NOT NULL CHECK (octet_length(server) BETWEEN 1 AND 2048),
  remote_id text NOT NULL CHECK (char_length(remote_id) BETWEEN 1 AND 200),
  source_owner uuid NOT NULL,
  task_created_at bigint NOT NULL CHECK (task_created_at BETWEEN 0 AND 253402300799999),
  generation bigint NOT NULL CHECK (generation BETWEEN 1 AND 9007199254740991),
  entries jsonb NOT NULL CHECK (jsonb_typeof(entries) = 'array' AND jsonb_array_length(entries) <= 250),
  PRIMARY KEY (owner_id, work_id, server, remote_id),
  FOREIGN KEY (owner_id, work_id, kind) REFERENCES records(owner_id, id, kind) ON DELETE CASCADE
);

CREATE FUNCTION clear_deleted_taskies_time() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM taskies_time WHERE owner_id = NEW.owner_id AND work_id = NEW.id;
  RETURN NEW;
END $$;

CREATE TRIGGER clear_deleted_taskies_time
AFTER UPDATE OF deleted_at ON records FOR EACH ROW
WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL AND NEW.kind IN ('task', 'subtask'))
EXECUTE FUNCTION clear_deleted_taskies_time();

DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE taskies_time FROM readonly;
  END IF;
END
$$;
