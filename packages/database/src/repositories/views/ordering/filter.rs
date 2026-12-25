use jiff::civil::Date;
use milestones_core::{
    AssigneeTest, TaskDateField, TaskDateTest, TaskFilter, TaskFilterPredicate, TaskIteration,
};
use sqlx::{Postgres, QueryBuilder};

use crate::repositories::filter::{association, clauses, comparison, date as date_test};
use crate::repositories::work::{priority, status};

// Check membership without multiplying the task rows used by count and page.
// The outer snapshot already verified the live project and task.
const LABEL: &str = "EXISTS (
    SELECT 1 FROM label_assignments a
    JOIN records ar USING (owner_id, id, kind)
    JOIN labels l ON l.owner_id = a.owner_id AND l.id = a.label_id
    JOIN records lr ON lr.owner_id = l.owner_id AND lr.id = l.id AND lr.kind = l.kind
    WHERE a.owner_id = w.owner_id AND a.project_id = w.project_id
      AND a.work_id = w.id AND a.work_kind = w.kind AND a.active
      AND (l.project_id IS NULL OR l.project_id = w.project_id)
      AND ar.deleted_at IS NULL AND lr.deleted_at IS NULL";

const GOAL: &str = "EXISTS (
    SELECT 1 FROM projects p
    JOIN goals g ON g.owner_id = p.owner_id AND g.id = p.goal_id
    JOIN records gr ON gr.owner_id = g.owner_id AND gr.id = g.id AND gr.kind = g.kind
    WHERE p.owner_id = w.owner_id AND p.id = w.project_id AND gr.deleted_at IS NULL";

const ASSIGNEE: &str = "EXISTS (
    SELECT 1 FROM work_assignees a
    WHERE a.owner_id = w.owner_id AND a.work_id = w.id";

fn assignee(query: &mut QueryBuilder<Postgres>, test: &AssigneeTest) {
    match test {
        AssigneeTest::Me => {
            query.push("FALSE");
            return;
        }
        AssigneeTest::Present(present) => {
            query
                .push(if *present { "" } else { "NOT " })
                .push(ASSIGNEE);
        }
        AssigneeTest::Account(account) => {
            query
                .push(ASSIGNEE)
                .push(" AND a.account_id = ")
                .push_bind(*account);
        }
        AssigneeTest::Username(name) => {
            query
                .push(ASSIGNEE)
                .push(" AND a.account_id = (SELECT id FROM auth.accounts_named(ARRAY[")
                .push_bind(name.clone())
                .push("]))");
        }
    }
    query.push(")");
}

// Resolve the target independently for each assigned field. The cycle ordinal
// follows its dates, so the nearest previous or next cycle can use ordinal order.
fn iteration(query: &mut QueryBuilder<Postgres>, relative: TaskIteration, today: Date) {
    query.push(
        "EXISTS (
            SELECT 1 FROM task_field_values v
            JOIN records fr ON fr.owner_id = v.owner_id AND fr.id = v.field_id
              AND fr.kind = 'project_field' AND fr.deleted_at IS NULL
            WHERE v.owner_id = w.owner_id AND v.project_id = w.project_id AND v.task_id = w.id
              AND v.field_type = 'iteration' AND v.iteration_id = (
                SELECT i.id FROM project_field_iterations i
                WHERE i.owner_id = v.owner_id AND i.project_id = v.project_id AND i.field_id = v.field_id ",
    );
    match relative {
        TaskIteration::Current => {
            query
                .push(" AND i.first_date <= ")
                .push_bind(today.to_string())
                .push("::text::date");
            query
                .push(" AND i.last_date >= ")
                .push_bind(today.to_string())
                .push("::text::date");
        }
        TaskIteration::Next => {
            query
                .push(" AND i.first_date > ")
                .push_bind(today.to_string())
                .push("::text::date");
            query.push(" ORDER BY i.ordinal ASC");
        }
        TaskIteration::Previous => {
            query
                .push(" AND i.last_date < ")
                .push_bind(today.to_string())
                .push("::text::date");
            query.push(" ORDER BY i.ordinal DESC");
        }
    }
    query.push(" LIMIT 1))");
}

const NUMBER_VALUE: &str = "EXISTS (
    SELECT 1 FROM task_field_values v
    WHERE v.owner_id = w.owner_id AND v.project_id = w.project_id
      AND v.task_id = w.id AND v.field_type = 'number' AND v.field_id = ";

const DATE_VALUE: &str = "EXISTS (
    SELECT 1 FROM task_field_values v
    WHERE v.owner_id = w.owner_id AND v.project_id = w.project_id
      AND v.task_id = w.id AND v.field_type = 'date' AND v.field_id = ";

fn date(query: &mut QueryBuilder<Postgres>, field: TaskDateField, test: TaskDateTest) {
    let column = match field {
        TaskDateField::Start => "w.start_date",
        TaskDateField::Due => "w.due_date",
        TaskDateField::Custom(id) => {
            if test == TaskDateTest::Present(false) {
                query.push("NOT ");
            }
            query.push(DATE_VALUE).push_bind(id).push(" AND ");
            "v.date_value"
        }
    };
    let custom = matches!(field, TaskDateField::Custom(_));
    let test = if custom && test == TaskDateTest::Present(false) {
        TaskDateTest::Present(true)
    } else {
        test
    };
    date_test(query, column, test);
    if custom {
        query.push(")");
    }
}

// Only typed column and operator choices become SQL.
pub(super) fn apply(query: &mut QueryBuilder<Postgres>, filter: &TaskFilter) {
    clauses(query, filter.clauses(), |query, predicate| {
        match *predicate {
            TaskFilterPredicate::Label(ref test) => {
                association(
                    query,
                    |query| {
                        query.push(LABEL);
                    },
                    "l.name",
                    test,
                );
            }
            TaskFilterPredicate::Goal(ref test) => {
                association(
                    query,
                    |query| {
                        query.push(GOAL);
                        if let Some(reader) = filter.reader() {
                            query.push(" AND (g.owner_id = ").push_bind(reader)
                            .push(" OR EXISTS (SELECT 1 FROM members m WHERE m.owner_id = g.owner_id
                              AND m.record_id = g.id AND m.kind = 'goal' AND m.accepted_at IS NOT NULL
                              AND m.account_id = ").push_bind(reader).push("))");
                        }
                    },
                    "g.title",
                    test,
                );
            }
            TaskFilterPredicate::Assignee(ref test) => assignee(query, test),
            TaskFilterPredicate::Status(value) => {
                query.push("w.status = ").push_bind(status(value));
            }
            TaskFilterPredicate::Priority(value) => {
                query.push("w.priority = ").push_bind(priority(value));
            }
            TaskFilterPredicate::EstimatePresent(present) => {
                query.push(if present {
                    "w.estimate_points IS NOT NULL"
                } else {
                    "w.estimate_points IS NULL"
                });
            }
            TaskFilterPredicate::Estimate {
                comparison: operator,
                value,
            } => {
                // An unset estimate is distinct from zero and must match
                // a negated comparison, just like an unset date.
                query
                    .push("COALESCE(w.estimate_points")
                    .push(comparison(operator))
                    .push_bind(value)
                    .push(", FALSE)");
            }
            TaskFilterPredicate::Number {
                field,
                comparison: operator,
                value,
            } => {
                query
                    .push(NUMBER_VALUE)
                    .push_bind(field)
                    .push(" AND v.number_value")
                    .push(comparison(operator))
                    .push_bind(value)
                    .push(")");
            }
            TaskFilterPredicate::Iteration { relative, today } => {
                iteration(query, relative, today);
            }
            TaskFilterPredicate::Date { field, test } => {
                date(query, field, test);
            }
        }
    });
}
