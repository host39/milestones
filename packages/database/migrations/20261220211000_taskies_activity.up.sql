ALTER TABLE record_activity ADD COLUMN source text
  CHECK (source IS NULL OR (source = 'taskies' AND kind IN ('project', 'task', 'subtask')));

ALTER TABLE work_links ADD COLUMN taskies_sync_at bigint
  CHECK (taskies_sync_at IS NULL OR app = 'taskies');
