use milestones_core::{SortDirection, TaskSortField, ViewSort};
use sqlx::{Database, QueryBuilder};

use crate::repositories::views::ordering::sql::MANUAL;

// SQL expressions come only from typed keys. The title_key column stores a
// locale-independent folded key, and dates are ISO text or native dates.
pub(super) fn apply<DB: Database>(query: &mut QueryBuilder<DB>, sort: &ViewSort) {
    query.push(" ORDER BY ");
    for level in sort.levels() {
        query.push(match level.field {
            TaskSortField::Title => "w.title_key",
            TaskSortField::Status => "CASE w.status WHEN 'todo' THEN 0 WHEN 'in_progress' THEN 1 WHEN 'done' THEN 2 END",
            TaskSortField::Priority => "CASE w.priority WHEN 'low' THEN 0 WHEN 'medium' THEN 1 WHEN 'high' THEN 2 WHEN 'urgent' THEN 3 END",
            TaskSortField::Start => "w.start_date",
            TaskSortField::Due => "w.due_date",
        });
        query.push(match level.direction {
            SortDirection::Asc => " ASC NULLS LAST, ",
            SortDirection::Desc => " DESC NULLS LAST, ",
        });
    }
    query.push(MANUAL);
}
