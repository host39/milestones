-- Existing invitations have no title. A device can still decline them.
ALTER TABLE sealed_members
    ADD COLUMN title_kid text,
    ADD COLUMN sealed_title text,
    ADD CONSTRAINT sealed_members_title CHECK (
        (title_kid IS NULL AND sealed_title IS NULL)
        OR (accepted_at IS NULL AND title_kid IS NOT NULL AND sealed_title IS NOT NULL
            AND octet_length(title_kid) = 22 AND octet_length(sealed_title) BETWEEN 1 AND 960)
    );
