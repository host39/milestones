-- Removing revision offsets or retirement markers after a replacement would
-- invalidate history and disconnect the file cleanup queue.
DO $$
BEGIN
  IF EXISTS (SELECT FROM records WHERE retired OR revision_base <> 0)
     OR EXISTS (SELECT FROM retired_attachments) THEN
    RAISE EXCEPTION 'Restore the pre-upgrade snapshot before reverting backup replacement';
  END IF;
END
$$;

DROP TRIGGER protect_activity_delete ON record_activity;
DROP FUNCTION protect_activity_delete();
DROP TRIGGER immutable_record_activity ON record_activity;
CREATE TRIGGER immutable_record_activity
BEFORE UPDATE OR DELETE OR TRUNCATE ON record_activity
FOR EACH STATEMENT EXECUTE FUNCTION reject_activity_change();
DROP TABLE retired_attachments;
ALTER TABLE records DROP COLUMN retired, DROP COLUMN revision_base;
