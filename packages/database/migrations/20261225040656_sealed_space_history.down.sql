ALTER TABLE sealed_spaces
    DROP COLUMN previous_history,
    DROP COLUMN history,
    DROP COLUMN restore_seq;
