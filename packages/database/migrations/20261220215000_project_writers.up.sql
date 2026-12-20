ALTER TABLE project_readers ADD COLUMN write_tasks boolean NOT NULL DEFAULT false;
ALTER TABLE project_readers
    ADD CONSTRAINT project_writers_can_read CHECK (NOT write_tasks OR read_tasks);

ALTER TABLE record_activity DROP CONSTRAINT record_activity_check;
ALTER TABLE record_activity ADD CONSTRAINT record_activity_shared_actor
    CHECK (user_id = owner_id OR (kind IN ('task', 'project') AND source IS NULL AND (status OR priority OR progress)));
