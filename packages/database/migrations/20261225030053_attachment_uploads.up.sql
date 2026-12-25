-- The storage root is exclusively locked by its writer. On restart it reclaims
-- abandoned reservations before admitting any new requests.
CREATE TABLE attachment_uploads (
  byte_size  bigint NOT NULL CHECK (byte_size >= 0),
  file_id    uuid   PRIMARY KEY,
  owner_id   uuid   NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
  purpose    text   NOT NULL CHECK (purpose IN ('attachment', 'sealed', 'plain'))
);

CREATE INDEX attachment_uploads_owner_idx ON attachment_uploads (owner_id, purpose);
