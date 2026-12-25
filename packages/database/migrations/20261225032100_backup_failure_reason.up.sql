ALTER TABLE backup_exports ADD COLUMN failure_reason text
  CHECK (failure_reason IS NULL OR (state = 'failed' AND failure_reason IN (
    'files', 'records', 'metadata', 'archive', 'restore'
  )));
