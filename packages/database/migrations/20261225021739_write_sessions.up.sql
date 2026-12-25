-- An application row to lock while committing a write. RSAuth removes it on sign-out.
CREATE TABLE write_sessions (
  session_id uuid PRIMARY KEY REFERENCES auth.sessions (id) ON DELETE CASCADE
);
