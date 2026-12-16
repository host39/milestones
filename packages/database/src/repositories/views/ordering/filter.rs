use milestones_core::{
    TaskDateComparison, TaskDateField, TaskDateTest, TaskFilter, TaskFilterPredicate,
};
use sqlx::{Database, Encode, QueryBuilder, Type};

use crate::repositories::work::{priority, status};

fn comparison(value: TaskDateComparison) -> &'static str {
    match value {
        TaskDateComparison::Equal => " = ",
        TaskDateComparison::Less => " < ",
        TaskDateComparison::LessOrEqual => " <= ",
        TaskDateComparison::Greater => " > ",
        TaskDateComparison::GreaterOrEqual => " >= ",
    }
}

// Only typed column/operator choices become SQL. Date values are canonical ISO
// text on both drivers, with an explicit cast for PostgreSQL's native dates.
pub(super) fn apply<DB: Database>(
    query: &mut QueryBuilder<DB>,
    filter: &TaskFilter,
    date_cast: &'static str,
) where
    &'static str: Encode<'static, DB> + Type<DB>,
    String: Encode<'static, DB> + Type<DB>,
{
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
                TaskFilterPredicate::Status(value) => {
                    query.push("w.status = ").push_bind(status(value));
                }
                TaskFilterPredicate::Priority(value) => {
                    query.push("w.priority = ").push_bind(priority(value));
                }
                TaskFilterPredicate::Date { field, test } => {
                    let column = match field {
                        TaskDateField::Start => "w.start_date",
                        TaskDateField::Due => "w.due_date",
                    };
                    match test {
                        TaskDateTest::Present(present) => {
                            query.push(column).push(if present {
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
                }
            }
        }
        query.push(")");
    }
}
