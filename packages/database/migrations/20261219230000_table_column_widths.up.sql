ALTER TABLE project_views
    ADD COLUMN table_column_widths jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD CONSTRAINT project_views_table_column_widths
        CHECK (jsonb_typeof(table_column_widths) = 'object'
            AND (layout = 'table' OR table_column_widths = '{}'::jsonb));
