-- Refuse rollback while any encrypted account still has a private links record.
ALTER TABLE sealed_records
  DROP CONSTRAINT sealed_records_kind_check,
  ADD CONSTRAINT sealed_records_kind_check CHECK (kind IN (
    'goal', 'project', 'work', 'field', 'view', 'label', 'label_assignment',
    'dependency', 'attachment', 'comment', 'status_update', 'activity', 'chat', 'inbox'
  ));
