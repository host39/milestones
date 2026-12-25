-- A selected export replaces only an archive with the same project selection.
DROP INDEX backup_ready;
CREATE UNIQUE INDEX backup_ready ON backup_exports (owner_id, project_ids) NULLS NOT DISTINCT WHERE state = 'ready';
