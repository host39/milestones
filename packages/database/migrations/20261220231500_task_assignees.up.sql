CREATE TABLE task_assignees (
    owner_id uuid NOT NULL,
    project_id uuid NOT NULL,
    task_id uuid NOT NULL,
    task_kind text NOT NULL DEFAULT 'task' CHECK (task_kind = 'task'),
    assignee_id uuid NOT NULL,
    PRIMARY KEY (owner_id, project_id, task_id),
    FOREIGN KEY (owner_id, project_id, task_id, task_kind)
        REFERENCES work_items (owner_id, project_id, id, kind) ON DELETE CASCADE,
    FOREIGN KEY (owner_id, project_id, assignee_id)
        REFERENCES project_readers (owner_id, project_id, reader_id) ON DELETE CASCADE
);

CREATE INDEX task_assignees_grant_idx ON task_assignees (owner_id, project_id, assignee_id);

DO $$
BEGIN
    IF EXISTS (SELECT FROM pg_catalog.pg_roles WHERE rolname = 'readonly') THEN
        REVOKE SELECT ON TABLE task_assignees FROM readonly;
    END IF;
END
$$;
