use jiff::civil::Date;
use milestones_core::{
    TaskComparison, TaskDateField, TaskDateTest, TaskFilter, TaskFilterPredicate, TaskIteration,
    TaskNameTest,
};
use sqlx::{Postgres, QueryBuilder};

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

fn association(
    query: &mut QueryBuilder<Postgres>,
    lookup: &'static str,
    name: &'static str,
    test: &TaskNameTest,
) {
    if matches!(test, TaskNameTest::Present(false)) {
        query.push("NOT ");
    }
    query.push(lookup);
    if let TaskNameTest::Any(names) = test {
        query.push(" AND ").push(name).push(r#" COLLATE "C" IN ("#);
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
                .push("::text::date")
                .push(", FALSE)");
        }
    }
    if custom {
        query.push(")");
    }
}

// Only typed column and operator choices become SQL.
pub(super) fn apply(query: &mut QueryBuilder<Postgres>, filter: &TaskFilter) {
    for clause in filter.clauses() {
        query.push(if clause.negated {
            " AND NOT ("
        } else {
            " AND ("
        });
        for (index, predicate) in clause.any.iter().enumerate() {
            if index != 0 {
                query.push(" OR ");
            }
            match *predicate {
                TaskFilterPredicate::Label(ref test) => association(query, LABEL, "l.name", test),
                TaskFilterPredicate::Goal(ref test) => association(query, GOAL, "g.title", test),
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
        }
        query.push(")");
    }
}
