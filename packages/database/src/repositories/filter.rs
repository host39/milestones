use milestones_core::{FilterClause, TaskComparison, TaskDateTest, TaskNameTest};
use sqlx::{Postgres, QueryBuilder};

pub(super) fn comparison(value: TaskComparison) -> &'static str {
    match value {
        TaskComparison::Equal => " = ",
        TaskComparison::Less => " < ",
        TaskComparison::LessOrEqual => " <= ",
        TaskComparison::Greater => " > ",
        TaskComparison::GreaterOrEqual => " >= ",
    }
}

pub(super) fn association(
    query: &mut QueryBuilder<Postgres>,
    lookup: impl FnOnce(&mut QueryBuilder<Postgres>),
    column: &'static str,
    test: &TaskNameTest,
) {
    if matches!(test, TaskNameTest::Present(false)) {
        query.push("NOT ");
    }
    lookup(query);
    if let TaskNameTest::Any(values) = test {
        query.push(" AND ");
        names(query, column, values);
    }
    query.push(")");
}

pub(super) fn names(query: &mut QueryBuilder<Postgres>, column: &'static str, values: &[String]) {
    query.push(column).push(r#" COLLATE "C" IN ("#);
    let mut list = query.separated(", ");
    for value in values {
        list.push_bind(value.as_str());
    }
    query.push(")");
}

pub(super) fn date(query: &mut QueryBuilder<Postgres>, column: &'static str, test: TaskDateTest) {
    match test {
        TaskDateTest::Present(present) => {
            query
                .push(column)
                .push(if present { " IS NOT NULL" } else { " IS NULL" });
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
}

// Only typed columns and operators become SQL. Each alternative must evaluate
// to TRUE or FALSE so negation also works when a field is unset.
pub(super) fn clauses<'a, P: 'a>(
    query: &mut QueryBuilder<Postgres>,
    clauses: impl IntoIterator<Item = &'a FilterClause<P>>,
    apply: impl Fn(&mut QueryBuilder<Postgres>, &P),
) {
    for clause in clauses {
        query.push(if clause.negated {
            " AND NOT ("
        } else {
            " AND ("
        });
        for (index, predicate) in clause.any.iter().enumerate() {
            if index != 0 {
                query.push(" OR ");
            }
            apply(query, predicate);
        }
        query.push(")");
    }
}
