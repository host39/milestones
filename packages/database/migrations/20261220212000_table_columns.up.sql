ALTER TABLE project_views
    ADD COLUMN table_columns text[] NOT NULL DEFAULT '{}',
    ADD CONSTRAINT project_views_table_columns
        CHECK (cardinality(table_columns) <= 104
            AND (cardinality(table_columns) = 0
                OR (layout = 'table' AND array_position(table_columns, 'title') IS NOT NULL)));
