DROP TRIGGER reserve_revived_record_id ON sealed_records;
DROP TRIGGER reserve_record_id ON sealed_records;
DROP TRIGGER reserve_record_id ON records;
DROP FUNCTION reserve_record_id();
DROP FUNCTION reservation_kind(text);
DROP TABLE record_reservations;
