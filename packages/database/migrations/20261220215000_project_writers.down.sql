ALTER TABLE project_readers DROP COLUMN write_tasks;

ALTER TABLE record_activity DROP CONSTRAINT record_activity_shared_actor;
-- Preserve the actual actors of existing activity while restoring the previous write rule.
ALTER TABLE record_activity ADD CONSTRAINT record_activity_check CHECK (user_id = owner_id) NOT VALID;
