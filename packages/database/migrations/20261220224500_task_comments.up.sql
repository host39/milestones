CREATE TABLE task_comments (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL,
    project_id uuid NOT NULL,
    task_id uuid NOT NULL,
    task_kind text NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
    author_id uuid NOT NULL,
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 2000),
    created_at bigint NOT NULL,
    FOREIGN KEY (owner_id, project_id, task_id, task_kind)
        REFERENCES work_items (owner_id, project_id, id, kind) ON DELETE CASCADE
);

CREATE INDEX task_comments_thread_idx
    ON task_comments (owner_id, project_id, task_id, created_at DESC, id DESC);

-- Threads are available only through the task-scoped authorization path.
DO $$
BEGIN
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
        REVOKE SELECT ON TABLE task_comments FROM readonly;
    END IF;
END
$$;
