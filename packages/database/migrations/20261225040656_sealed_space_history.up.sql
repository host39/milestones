-- A restored sequence can overtake a disconnected device before it returns.
ALTER TABLE sealed_spaces
    ADD COLUMN restore_seq bigint NOT NULL DEFAULT 0 CHECK (restore_seq >= 0 AND restore_seq <= seq),
    ADD COLUMN history uuid NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN previous_history uuid;
