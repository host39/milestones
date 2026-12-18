use jiff::civil::Date;
use milestones_core::{
    TaskComparison, TaskDateField, TaskDateTest, TaskFilter, TaskFilterPredicate, TaskIteration,
    TaskNameTest,
};
use sqlx::{Database, Encode, QueryBuilder, Type};
use uuid::Uuid;

use crate::repositories::work::{priority, status};

fn comparison(value: TaskComparison) -> &'static str {
    match value {
        TaskComparison::Equal => " = ",
        TaskComparison::Less => " < ",
        TaskComparison::LessOrEqual => " <= ",
        TaskComparison::Greater => " > ",
        TaskComparison::GreaterOrEqual => " >= ",
    }
}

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

fn association<DB: Database>(
    query: &mut QueryBuilder<DB>,
    lookup: &'static str,
    name: &'static str,
    collation: &'static str,
    test: &TaskNameTest,
) where
    for<'a> &'a str: Encode<'a, DB> + Type<DB>,
{
    if matches!(test, TaskNameTest::Present(false)) {
        query.push("NOT ");
    }
    query.push(lookup);
    if let TaskNameTest::Any(names) = test {
        query.push(" AND ").push(name).push(collation).push(" IN (");
        let mut list = query.separated(", ");
        for value in names {
            list.push_bind(value.as_str());
        }
        query.push(")");
    }
    query.push(")");
}

// Resolve the target independently for each assigned field. The cycle ordinal
// follows its dates, so the nearest previous or next cycle can use ordinal order.
fn iteration<DB: Database>(
    query: &mut QueryBuilder<DB>,
    relative: TaskIteration,
    today: Date,
    date_cast: &'static str,
) where
    String: Encode<'static, DB> + Type<DB>,
{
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
                .push(date_cast);
            query
                .push(" AND i.last_date >= ")
                .push_bind(today.to_string())
                .push(date_cast);
        }
        TaskIteration::Next => {
            query
                .push(" AND i.first_date > ")
                .push_bind(today.to_string())
                .push(date_cast);
            query.push(" ORDER BY i.ordinal ASC");
        }
        TaskIteration::Previous => {
            query
                .push(" AND i.last_date < ")
                .push_bind(today.to_string())
                .push(date_cast);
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

fn date<DB: Database>(
    query: &mut QueryBuilder<DB>,
    field: TaskDateField,
    test: TaskDateTest,
    date_cast: &'static str,
) where
    String: Encode<'static, DB> + Type<DB>,
    Uuid: Encode<'static, DB> + Type<DB>,
{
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
    match test {
        TaskDateTest::Present(present) => {
            query.push(column).push(if present || custom {
                " IS NOT NULL"
            } else {
                " IS NULL"
            });
        }
        TaskDateTest::Compare {
            comparison: op,
            date,
        } => {
            // NULL must be false before applying the outer NOT.
            query
                .push("COALESCE(")
                .push(column)
                .push(comparison(op))
                .push_bind(date.to_string())
                .push(date_cast)
                .push(", FALSE)");
        }
    }
    if custom {
        query.push(")");
    }
}

// Only typed column/operator choices become SQL. Date values are canonical ISO
// text on both drivers, with an explicit cast for PostgreSQL's native dates.
pub(super) fn apply<DB: Database>(
    query: &mut QueryBuilder<DB>,
    filter: &TaskFilter,
    date_cast: &'static str,
    collation: &'static str,
) where
    for<'a> &'a str: Encode<'a, DB> + Type<DB>,
    String: Encode<'static, DB> + Type<DB>,
    Uuid: Encode<'static, DB> + Type<DB>,
    f64: Encode<'static, DB> + Type<DB>,
{
    for clause in filter.clauses() {
        // A 2048-character filter can exceed SQLite's expression depth of 1000.
        // Group alternatives in blocks of 32 under the same optional negation.
        query.push(if clause.negated {
            " AND NOT (("
        } else {
            " AND (("
        });
        for (index, predicate) in clause.any.iter().enumerate() {
            if index != 0 {
                query.push(if index.is_multiple_of(32) {
                    ") OR ("
                } else {
                    " OR "
                });
            }
            match *predicate {
                TaskFilterPredicate::Label(ref test) => {
                    association(query, LABEL, "l.name", collation, test)
                }
                TaskFilterPredicate::Goal(ref test) => {
                    association(query, GOAL, "g.title", collation, test)
                }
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
                    iteration(query, relative, today, date_cast);
                }
                TaskFilterPredicate::Date { field, test } => {
                    date(query, field, test, date_cast);
                }
            }
        }
        query.push("))");
    }
}
