-- Local revisions must advance even when restoring the same IDs from an older
-- archive. Preserve the archive's original sequence when exporting again.
ALTER TABLE records
  ADD COLUMN revision_base bigint NOT NULL DEFAULT 0 CHECK (revision_base >= 0 AND revision_base < revision),
  ADD COLUMN retired boolean NOT NULL DEFAULT false CHECK (NOT retired OR deleted_at IS NOT NULL);

-- A replacement queues only the caller's former physical files. Absence of
-- attachment metadata alone never permits removal of a published file.
CREATE TABLE retired_attachments (
  file_id uuid PRIMARY KEY,
  owner_id uuid NOT NULL
);
DO $$
BEGIN
  IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
    REVOKE SELECT ON TABLE retired_attachments FROM readonly;
  END IF;
END
$$;

DROP TRIGGER immutable_record_activity ON record_activity;
CREATE TRIGGER immutable_record_activity
BEFORE UPDATE OR TRUNCATE ON record_activity
FOR EACH STATEMENT EXECUTE FUNCTION reject_activity_change();

CREATE FUNCTION protect_activity_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF current_setting('milestones.replace_owner', true) = OLD.owner_id::text THEN
    RETURN OLD;
  END IF;
  RAISE EXCEPTION 'Activity is append-only';
END;
$$;

CREATE TRIGGER protect_activity_delete
BEFORE DELETE ON record_activity
FOR EACH ROW EXECUTE FUNCTION protect_activity_delete();
