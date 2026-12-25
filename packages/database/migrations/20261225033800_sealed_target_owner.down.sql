ALTER TABLE sealed_spaces
  DROP CONSTRAINT sealed_spaces_owner_record_key,
  ADD CONSTRAINT sealed_spaces_record_id_key UNIQUE (record_id);
