-- mcp_connections: apply. Order columns per .claude/rules/postgres-column-alignment.md.
CREATE TABLE mcp_connections (
  expires_at        timestamptz NOT NULL,
  token_id          uuid        PRIMARY KEY,
  owner_id          uuid        NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  disconnected      boolean     NOT NULL DEFAULT false,
  allow_destructive boolean     NOT NULL,
  project_ids       uuid[]      CHECK (cardinality(project_ids) BETWEEN 1 AND 100)
);

CREATE INDEX mcp_connections_owner ON mcp_connections (owner_id);

DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE mcp_connections FROM readonly;
  END IF;
END
$$;
