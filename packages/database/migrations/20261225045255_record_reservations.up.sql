-- Changing storage formats must not free a planning ID. Block writers while
-- backfilling, including writers using an older version of the application.
LOCK TABLE records, sealed_records, sealed_spaces IN SHARE ROW EXCLUSIVE MODE;

CREATE TABLE record_reservations (
  id          uuid    NOT NULL,
  owner_id    uuid    NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  sealed_only boolean NOT NULL DEFAULT false,
  kind        text    NOT NULL,
  PRIMARY KEY (id, owner_id, kind)
);

-- A sealed envelope does not reveal whether work is a task or subtask.
CREATE FUNCTION reservation_kind(text) RETURNS text LANGUAGE sql IMMUTABLE STRICT AS $$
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

-- An older installation can already contain the same ID in two accounts.
-- Preserve every claim. Keep the existing plaintext claim (if any), and let
-- ambiguous encrypted copies move and sync without allocating their ID anew.
WITH observations AS (
  SELECT id, owner_id, reservation_kind(kind) AS kind, true AS plain FROM records
  UNION ALL
  SELECT r.id, s.owner_id, reservation_kind(r.kind), false
    FROM sealed_records r JOIN sealed_spaces s ON s.id = r.space_id
    WHERE r.sealed IS NOT NULL OR r.version > 1
), claims AS (
  SELECT id, owner_id, kind, bool_or(plain) AS plain
  FROM observations WHERE kind IS NOT NULL GROUP BY id, owner_id, kind
)
INSERT INTO record_reservations (id, owner_id, kind, sealed_only)
SELECT id, owner_id, kind, NOT plain AND count(*) OVER (PARTITION BY id) > 1
FROM claims;

CREATE UNIQUE INDEX record_reservations_id ON record_reservations (id) WHERE NOT sealed_only;
CREATE INDEX record_reservations_owner ON record_reservations (owner_id);

CREATE FUNCTION reserve_record_id() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  claimant uuid;
  matches boolean;
  encrypted boolean := TG_TABLE_NAME = 'sealed_records';
BEGIN
  IF encrypted THEN
    -- The space's owner holds the reservation, even when an editor writes.
    SELECT owner_id INTO STRICT claimant FROM sealed_spaces WHERE id = NEW.space_id;
  ELSE
    claimant := NEW.owner_id;
  END IF;

  -- An initial insert races on the unique index. Same-owner encrypted moves
  -- can race too. Only an explicit replacement or decryption may restore a
  -- retired reservation to plaintext.
  SELECT bool_or(owner_id = claimant AND kind = reservation_kind(NEW.kind) AND
         (encrypted OR (NOT sealed_only AND
          current_setting('milestones.replace_owner', true) IS NOT DISTINCT FROM claimant::text)))
  INTO matches FROM record_reservations WHERE id = NEW.id;
  IF matches IS NULL THEN
    INSERT INTO record_reservations (id, owner_id, kind)
    VALUES (NEW.id, claimant, reservation_kind(NEW.kind))
    ON CONFLICT (id, owner_id, kind) DO NOTHING;
  ELSIF NOT matches THEN
    RAISE unique_violation USING CONSTRAINT = 'record_reservations_id',
      MESSAGE = 'A planning record ID is already reserved';
  END IF;
  RETURN NEW;
END;
$$;

-- AFTER INSERT sees only rows actually created by an upsert. Tombstoning an
-- unknown envelope must not claim an ID, but writing its first content must.
CREATE TRIGGER reserve_record_id AFTER INSERT ON records
FOR EACH ROW EXECUTE FUNCTION reserve_record_id();
CREATE TRIGGER reserve_record_id AFTER INSERT ON sealed_records
FOR EACH ROW WHEN (NEW.sealed IS NOT NULL AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();
CREATE TRIGGER reserve_revived_record_id AFTER UPDATE ON sealed_records
FOR EACH ROW WHEN (OLD.sealed IS NULL AND NEW.sealed IS NOT NULL AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();

-- Like sealed_records, this private table has no reporting columns.
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE record_reservations FROM readonly;
  END IF;
END
$$;
