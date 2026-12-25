DROP TRIGGER reserve_record_id ON sealed_records;
DROP TRIGGER reserve_revived_record_id ON sealed_records;

-- Leave the former representation of each removal, preserving version and position.
ALTER TABLE sealed_records DROP CONSTRAINT sealed_removal_envelope;
UPDATE sealed_records SET kid = NULL, sealed = NULL WHERE removed;
ALTER TABLE sealed_records DROP COLUMN removed;

CREATE TRIGGER reserve_record_id AFTER INSERT ON sealed_records
FOR EACH ROW WHEN (NEW.sealed IS NOT NULL AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();

CREATE TRIGGER reserve_revived_record_id AFTER UPDATE ON sealed_records
FOR EACH ROW WHEN (OLD.sealed IS NULL AND NEW.sealed IS NOT NULL AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();
