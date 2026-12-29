-- Milestones baseline for a new PostgreSQL 18 database.
-- The RSAuth migrator installs auth.vaults and auth.sessions before this migration runs.

-- An application row to lock while committing a write. RSAuth removes it on sign-out.
CREATE TABLE write_sessions (
  session_id uuid PRIMARY KEY REFERENCES auth.sessions (id) ON DELETE CASCADE
);

-- Bind the local file store to this installation, including across database restores.
CREATE TABLE attachment_storage (
  id        uuid NOT NULL,
  root_id   uuid,
  singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton)
);
INSERT INTO attachment_storage (id) VALUES (uuidv7());

-- The storage root is exclusively locked by its writer. On restart it reclaims
-- abandoned reservations before admitting any new requests.
CREATE TABLE attachment_uploads (
  byte_size  bigint NOT NULL CHECK (byte_size >= 0),
  file_id    uuid   PRIMARY KEY,
  owner_id   uuid   NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE
);

CREATE INDEX attachment_uploads_owner_idx ON attachment_uploads (owner_id);

-- A replacement queues only the caller's former physical files. Absence of
-- attachment metadata alone never permits removal of a published file.
CREATE TABLE retired_attachments (
  file_id uuid PRIMARY KEY,
  owner_id uuid NOT NULL
);

CREATE TABLE owner_changes (
  revision bigint NOT NULL CHECK (revision > 0),
  owner_id uuid   PRIMARY KEY REFERENCES auth.vaults (user_id) ON DELETE CASCADE
);

-- A due row stays due while its session lock is held. A crash therefore needs
-- no lease expiry or schedule reset before another worker can reclaim it.
CREATE TABLE scheduled_jobs (
  next_run_at     timestamptz NOT NULL DEFAULT now(),
  last_started_at timestamptz,
  last_finished_at timestamptz,
  generation      bigint NOT NULL DEFAULT 0 CHECK (generation >= 0),
  cadence_seconds integer NOT NULL CHECK (cadence_seconds > 0),
  failures        integer NOT NULL DEFAULT 0 CHECK (failures >= 0),
  name            text PRIMARY KEY,
  last_error      text CHECK (last_error IN ('handler_failed', 'timed_out')),
  CHECK ((failures = 0) = (last_error IS NULL))
);

-- Audit actors survive account removal. Only the initiating authenticated user ID,
-- event, outcome, observation time and an encrypted transport peer are retained.
CREATE TABLE security_audit (
  id           uuid PRIMARY KEY DEFAULT uuidv7(),
  occurred_at  timestamptz NOT NULL DEFAULT clock_timestamp(),
  actor_id     uuid NOT NULL,
  peer_address bytea,
  event_type   text NOT NULL,
  outcome      text NOT NULL,
  CHECK (event_type = 'backup.restore' AND outcome IN ('succeeded','failed'))
);
CREATE INDEX security_audit_page ON security_audit (occurred_at, id);
CREATE INDEX security_audit_filter ON security_audit (event_type, occurred_at, id);

-- Only the retention worker sets the transaction-local expiration policy.
CREATE FUNCTION protect_security_audit() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  days integer;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    -- The operator's dedicated reseal pool may rewrap existing addresses during key rotation.
    IF current_setting('milestones.audit_reseal', true) = '1'
       AND OLD.peer_address IS NOT NULL AND NEW.peer_address IS NOT NULL
       AND ROW(NEW.id, NEW.occurred_at, NEW.actor_id, NEW.event_type, NEW.outcome)
           IS NOT DISTINCT FROM ROW(OLD.id, OLD.occurred_at, OLD.actor_id, OLD.event_type, OLD.outcome) THEN
      RETURN NEW;
    END IF;
  ELSIF TG_OP = 'DELETE' THEN
    days := NULLIF(current_setting('milestones.audit_retention_days', true), '')::integer;
    IF days BETWEEN 1 AND 3650 AND OLD.occurred_at < now() - days * interval '24 hours' THEN
      RETURN OLD;
    END IF;
  END IF;
  RAISE EXCEPTION 'Security audit is append-only';
END;
$$;
CREATE TRIGGER security_audit_no_truncate BEFORE TRUNCATE ON security_audit
FOR EACH STATEMENT EXECUTE FUNCTION protect_security_audit();
CREATE TRIGGER security_audit_immutable BEFORE UPDATE OR DELETE ON security_audit
FOR EACH ROW EXECUTE FUNCTION protect_security_audit();

-- Account settings, outside planning snapshots and the change feed. Without a row MCP is off.
-- NULL project_ids selects every project. A listed project may be deleted later.
CREATE TABLE mcp_settings (
  owner_id          uuid    PRIMARY KEY REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  enabled           boolean NOT NULL,
  allow_destructive boolean NOT NULL,
  project_ids       uuid[]  CHECK (cardinality(project_ids) BETWEEN 1 AND 100)
);

-- The token and record may be gone when the owner reads this. RSAuth seals the earlier record
-- content in undo to this account and action.
CREATE TABLE mcp_actions (
  occurred_at timestamptz NOT NULL,
  undone_at   timestamptz,
  id          uuid        PRIMARY KEY,
  owner_id    uuid        NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  token_id    uuid        NOT NULL,
  record_id   uuid,
  tool        text        NOT NULL CHECK (octet_length(tool) BETWEEN 1 AND 64),
  outcome     text        NOT NULL CHECK (outcome IN ('started', 'succeeded', 'failed')),
  undo        bytea       CHECK (undo IS NULL OR outcome = 'succeeded')
);

CREATE INDEX mcp_actions_page ON mcp_actions (owner_id, id DESC);
CREATE INDEX mcp_actions_expiry ON mcp_actions (occurred_at);

CREATE TABLE mcp_connections (
  expires_at        timestamptz NOT NULL,
  token_id          uuid        PRIMARY KEY,
  owner_id          uuid        NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  disconnected      boolean     NOT NULL DEFAULT false,
  allow_destructive boolean     NOT NULL,
  project_ids       uuid[]      CHECK (cardinality(project_ids) BETWEEN 1 AND 100)
);

CREATE INDEX mcp_connections_owner ON mcp_connections (owner_id);

-- Each account owns exactly one vault. Starting over removes the account's encrypted spaces.
CREATE TABLE sealed_accounts (
  created_at timestamptz NOT NULL DEFAULT now(),
  next_upkeep_at timestamptz NOT NULL DEFAULT now(),
  owner_id   uuid PRIMARY KEY REFERENCES auth.vaults (user_id) ON DELETE CASCADE
);

CREATE INDEX sealed_accounts_upkeep_idx ON sealed_accounts (next_upkeep_at, owner_id);


-- What one key opens. The space of the account itself has the ID of the account, the others have
-- the ID of the RSAuth group that keeps their key.
-- A restore starts a new history at the position of the backup, because its sequence can overtake a
-- device that was disconnected.
CREATE TABLE sealed_spaces (
  seq              bigint NOT NULL DEFAULT 0 CHECK (seq >= 0),
  restore_seq      bigint NOT NULL DEFAULT 0 CHECK (restore_seq >= 0 AND restore_seq <= seq),
  id               uuid   PRIMARY KEY,
  owner_id         uuid   NOT NULL REFERENCES sealed_accounts (owner_id) ON DELETE CASCADE,
  record_id        uuid,
  goal_id          uuid,
  history          uuid   NOT NULL DEFAULT gen_random_uuid(),
  previous_history uuid,
  kind             text   NOT NULL CHECK (kind IN ('account', 'goal', 'project')),
  CONSTRAINT sealed_spaces_owner_record_key UNIQUE (owner_id, record_id),
  CHECK ((kind = 'account') = (id = owner_id)),
  CHECK ((kind = 'account') = (record_id IS NULL)),
  CHECK (goal_id IS NULL OR kind = 'project')
);

CREATE INDEX sealed_spaces_owner_idx ON sealed_spaces (owner_id);

-- Vault deletion cascades through application spaces. Queue owned RSAuth groups for removal by
-- the application. The IDs are enough, even after the owning account has started over.
CREATE TABLE retired_groups (id uuid PRIMARY KEY);

-- A hosted job may create an RSAuth group before it can commit an application space.
-- Cleanup must still see the reservation if the account starts over or is deleted.
CREATE TABLE pending_project_groups (
  id       uuid PRIMARY KEY,
  owner_id uuid NOT NULL,
  kid      text NOT NULL CHECK (octet_length(kid) = 22)
);

CREATE FUNCTION retire_group() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO retired_groups (id) VALUES (OLD.id) ON CONFLICT DO NOTHING;
  RETURN OLD;
END;
$$;

CREATE TRIGGER retire_group AFTER DELETE ON sealed_spaces
FOR EACH ROW WHEN (OLD.kind <> 'account') EXECUTE FUNCTION retire_group();

CREATE TABLE vault_cleanup (
  id boolean PRIMARY KEY CHECK (id),
  observed_at bigint NOT NULL
);

CREATE TABLE sealed_members (
  created_at  timestamptz NOT NULL DEFAULT now(),
  accepted_at timestamptz,
  space_id    uuid NOT NULL REFERENCES sealed_spaces (id) ON DELETE CASCADE,
  account_id  uuid NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE,
  role        text NOT NULL CHECK (role IN ('editor', 'viewer')),
  invited_as  bytea,
  title_kid    text CHECK (octet_length(title_kid) = 22),
  sealed_title text CHECK (octet_length(sealed_title) BETWEEN 1 AND 960),
  PRIMARY KEY (space_id, account_id),
  -- Pending invitations keep their handle and may include the encrypted title.
  CHECK ((accepted_at IS NULL) = (invited_as IS NOT NULL)),
  CHECK ((title_kid IS NULL) = (sealed_title IS NULL)),
  CHECK (accepted_at IS NULL OR title_kid IS NULL)
);

CREATE INDEX sealed_members_account_idx ON sealed_members (account_id);

-- Every account that may open a space. Someone in both a project and its goal has two rows.
CREATE VIEW sealed_access AS
SELECT id AS space_id, owner_id, owner_id AS account_id, 'owner'::text AS role FROM sealed_spaces
UNION ALL
SELECT s.id, s.owner_id, m.account_id, m.role FROM sealed_spaces s
  JOIN sealed_spaces t ON t.id = s.id OR (t.owner_id = s.owner_id AND t.record_id = s.goal_id)
  JOIN sealed_members m ON m.space_id = t.id
  WHERE m.accepted_at IS NOT NULL;

-- Files are encrypted on the device. Unreferenced files are removed after a day, or at start over.
CREATE TABLE sealed_files (
  created_at timestamptz NOT NULL DEFAULT now(),
  byte_size  bigint  NOT NULL CHECK (byte_size >= 0),
  id         uuid    PRIMARY KEY,
  owner_id   uuid    NOT NULL REFERENCES auth.vaults (user_id) ON DELETE CASCADE
);

CREATE INDEX sealed_files_owner_idx ON sealed_files (owner_id);

CREATE FUNCTION retire_sealed_file() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO retired_attachments (file_id, owner_id) VALUES (OLD.id, OLD.owner_id)
    ON CONFLICT DO NOTHING;
  RETURN OLD;
END;
$$;

CREATE TRIGGER retire_sealed_file AFTER DELETE ON sealed_files
FOR EACH ROW EXECUTE FUNCTION retire_sealed_file();

-- Ciphertext. A record that was removed from the space keeps a sealed proof of the removal.
CREATE TABLE sealed_records (
  feed_position bigint GENERATED BY DEFAULT AS IDENTITY UNIQUE,
  version  bigint NOT NULL CHECK (version > 0),
  seq      bigint NOT NULL CHECK (seq > 0),
  space_id uuid   NOT NULL REFERENCES sealed_spaces (id) ON DELETE CASCADE,
  id       uuid   NOT NULL,
  file_id  uuid   REFERENCES sealed_files (id),
  removed  boolean NOT NULL DEFAULT false,
  kind     text   NOT NULL CHECK (kind IN ('goal', 'project', 'progress', 'work', 'work_links', 'field', 'view', 'label',
    'label_assignment', 'dependency', 'attachment', 'comment', 'status_update', 'activity', 'chat', 'inbox')),
  kid      text   NOT NULL CHECK (char_length(kid) = 22),
  sealed   text   NOT NULL CHECK (sealed ~ '^[A-Za-z0-9_-]+$'),
  PRIMARY KEY (space_id, kind, id),
  UNIQUE (space_id, seq),
  CHECK (file_id IS NULL OR (kind = 'attachment' AND NOT removed))
);

CREATE INDEX sealed_records_file_idx ON sealed_records (file_id) WHERE file_id IS NOT NULL;

CREATE INDEX sealed_records_feed_idx ON sealed_records (space_id, kind, feed_position)
  WHERE kind IN ('project', 'work', 'label');

-- Public identities remain reserved, including after the envelope was removed.
CREATE TABLE record_reservations (
  id       uuid NOT NULL CONSTRAINT record_reservations_id PRIMARY KEY,
  owner_id uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  kind     text NOT NULL
);

CREATE INDEX record_reservations_owner ON record_reservations (owner_id);

-- Only an envelope that represents a distinct planning identity claims its ID.
CREATE FUNCTION reservation_kind(text) RETURNS text LANGUAGE sql IMMUTABLE STRICT AS $$
  SELECT CASE $1
    WHEN 'progress'      THEN NULL
    WHEN 'work_links'    THEN NULL
    WHEN 'comment'       THEN NULL
    WHEN 'status_update' THEN NULL
    WHEN 'activity'      THEN NULL
    WHEN 'chat'          THEN NULL
    WHEN 'inbox'         THEN NULL
    ELSE $1 END
$$;

CREATE FUNCTION reserve_record_id() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  claimant uuid;
  claimed_kind text := reservation_kind(NEW.kind);
BEGIN
  -- The space's owner holds the reservation, even when an editor writes.
  SELECT owner_id INTO STRICT claimant FROM sealed_spaces WHERE id = NEW.space_id;
  INSERT INTO record_reservations (id, owner_id, kind)
  VALUES (NEW.id, claimant, claimed_kind)
  ON CONFLICT (id) DO NOTHING;
  IF NOT FOUND AND NOT EXISTS (
    SELECT FROM record_reservations
    WHERE id = NEW.id AND owner_id = claimant AND kind = claimed_kind
  ) THEN
    RAISE unique_violation USING CONSTRAINT = 'record_reservations_id',
      MESSAGE = 'A planning record ID is already reserved';
  END IF;
  RETURN NEW;
END;
$$;

-- AFTER INSERT sees only rows that an upsert created. A removal can arrive before the space has the
-- live record, and must not reserve the ID.
CREATE TRIGGER reserve_record_id AFTER INSERT ON sealed_records
FOR EACH ROW WHEN (NOT NEW.removed AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();
CREATE TRIGGER reserve_revived_record_id AFTER UPDATE ON sealed_records
FOR EACH ROW WHEN (OLD.removed AND NOT NEW.removed AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();

-- A cluster-level readonly role may already have default grants in this
-- database. Apply the same restrictions as the reporting registry.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE write_sessions, attachment_storage, attachment_uploads,
      retired_attachments, owner_changes, security_audit, mcp_settings, mcp_actions,
      mcp_connections, sealed_accounts, sealed_spaces, retired_groups, pending_project_groups,
      vault_cleanup,
      sealed_members, sealed_access, sealed_files, sealed_records, record_reservations FROM readonly;
    REVOKE SELECT ON SEQUENCE sealed_records_feed_position_seq FROM readonly;
  END IF;
END
$$;
