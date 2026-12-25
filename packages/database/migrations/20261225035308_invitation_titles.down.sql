ALTER TABLE sealed_members
    DROP CONSTRAINT sealed_members_title,
    DROP COLUMN title_kid,
    DROP COLUMN sealed_title;
