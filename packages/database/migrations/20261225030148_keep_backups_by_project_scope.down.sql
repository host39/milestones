-- Creating the old constraint fails if it would make retained archives inaccessible.
DROP INDEX backup_ready;
CREATE UNIQUE INDEX backup_ready ON backup_exports (owner_id) WHERE state = 'ready';
