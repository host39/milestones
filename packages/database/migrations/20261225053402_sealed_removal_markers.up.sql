-- A removal carries an envelope under the same storage and quota rules as a live row.
-- Earlier unsealed removals keep their null envelope and version.
ALTER TABLE sealed_records
  ADD COLUMN removed boolean NOT NULL DEFAULT false,
  ADD CONSTRAINT sealed_removal_envelope CHECK (NOT removed OR (sealed IS NOT NULL AND file_id IS NULL));

-- A removal can arrive before this space has the live record. Its envelope
-- must not reserve the ID. The first live write still claims the identity.
DROP TRIGGER reserve_record_id ON sealed_records;
DROP TRIGGER reserve_revived_record_id ON sealed_records;

CREATE TRIGGER reserve_record_id AFTER INSERT ON sealed_records
FOR EACH ROW WHEN (NOT NEW.removed AND NEW.sealed IS NOT NULL AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();

CREATE TRIGGER reserve_revived_record_id AFTER UPDATE ON sealed_records
FOR EACH ROW WHEN ((OLD.sealed IS NULL OR OLD.removed) AND NOT NEW.removed
  AND NEW.sealed IS NOT NULL AND reservation_kind(NEW.kind) IS NOT NULL)
EXECUTE FUNCTION reserve_record_id();
