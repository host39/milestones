-- Keep app links in private records, independently of shared task edits.
ALTER TABLE sealed_records
  DROP CONSTRAINT sealed_records_kind_check,
  ADD CONSTRAINT sealed_records_kind_check CHECK (kind IN (
    'goal', 'project', 'work', 'work_links', 'field', 'view', 'label', 'label_assignment',
    'dependency', 'attachment', 'comment', 'status_update', 'activity', 'chat', 'inbox'
  ));
