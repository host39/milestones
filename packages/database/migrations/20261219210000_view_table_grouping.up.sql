ALTER TABLE project_views
    ADD COLUMN table_grouping text NOT NULL DEFAULT 'none',
    ADD CONSTRAINT project_views_table_grouping
        CHECK (
            table_grouping IN ('none', 'status', 'priority')
            AND (table_grouping = 'none' OR layout = 'table')
        );
