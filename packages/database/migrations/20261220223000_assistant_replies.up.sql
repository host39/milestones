CREATE TABLE assistant_replies (
  owner_id   uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  id         uuid NOT NULL,
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  prompt     text NOT NULL CHECK (octet_length(prompt) BETWEEN 1 AND 4096),
  reply      text NOT NULL CHECK (octet_length(reply) BETWEEN 1 AND 16000),
  PRIMARY KEY (owner_id, id)
);

CREATE INDEX assistant_replies_recent ON assistant_replies (owner_id, created_at DESC, id DESC);

-- The owner may have previously granted readonly SELECT on newly created tables.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE assistant_replies FROM readonly;
  END IF;
END
$$;
