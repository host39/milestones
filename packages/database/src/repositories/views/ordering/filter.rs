use milestones_core::{
    AssigneeTest, DomainResult, TaskDateField, TaskDateTest, TaskFilter, TaskFilterClause,
    TaskFilterPredicate, TaskIteration, TaskNameTest,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::PgViewRepository;
use crate::repositories::filter::{association, clauses, comparison, date as date_test};
use crate::repositories::views::ordering::read_error;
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

// A cycle ID is unique within one field. Resolve all three positions in one calendar
// scan per snapshot and reuse those exact pairs for totals, rows and repeated predicates.
#[derive(Default)]
struct Targets {
    fields: Vec<Uuid>,
    cycles: Vec<Uuid>,
}

pub(crate) struct ResolvedFilter {
    filter: TaskFilter,
    previous: Targets,
    current: Targets,
    next: Targets,
}

impl ResolvedFilter {
    pub(crate) fn is_empty(&self) -> bool {
        self.filter.clauses().is_empty()
    }

    fn iteration(&self, query: &mut QueryBuilder<Postgres>, relative: TaskIteration) {
        let targets = match relative {
            TaskIteration::Current => &self.current,
            TaskIteration::Next => &self.next,
            TaskIteration::Previous => &self.previous,
        };
        if targets.fields.is_empty() {
            query.push("FALSE");
            return;
        }
        query
            .push("EXISTS (SELECT FROM task_field_values v JOIN unnest(")
            .push_bind(&targets.fields)
            .push("::uuid[], ")
            .push_bind(&targets.cycles)
            .push(
                "::uuid[]) AS t(field_id, iteration_id) USING (field_id, iteration_id)
                WHERE v.owner_id=w.owner_id AND v.project_id=w.project_id AND v.task_id=w.id
                  AND v.field_type='iteration')",
            );
    }
}

impl PgViewRepository {
    pub(crate) async fn resolve_filter(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        project: Uuid,
        filter: TaskFilter,
    ) -> DomainResult<ResolvedFilter> {
        Self::validate_filter_fields(tx, owner, project, &filter).await?;
        let today = filter
            .clauses()
            .iter()
            .flat_map(|clause| &clause.any)
            .find_map(|predicate| match predicate {
                TaskFilterPredicate::Iteration { today, .. } => Some(*today),
                _ => None,
            });
        let mut result = ResolvedFilter {
            filter,
            previous: Targets::default(),
            current: Targets::default(),
            next: Targets::default(),
        };
        if let Some(today) = today {
            let rows = sqlx::query_as::<_, (Uuid, Uuid, i32)>(
                "SELECT DISTINCT ON (field_id, position) field_id, id, position
                 FROM (
                    SELECT i.field_id, i.id, i.ordinal,
                        CASE WHEN i.last_date < $3::text::date THEN -1
                             WHEN i.first_date > $3::text::date THEN 1 ELSE 0 END AS position
                    FROM project_field_iterations i
                    JOIN records r ON r.owner_id=i.owner_id AND r.id=i.field_id
                    WHERE i.owner_id=$1 AND i.project_id=$2 AND r.deleted_at IS NULL
                 ) cycles
                 ORDER BY field_id, position, CASE WHEN position=-1 THEN -ordinal ELSE ordinal END",
            )
            .bind(owner)
            .bind(project)
            .bind(today.to_string())
            .fetch_all(&mut **tx)
            .await
            .map_err(read_error)?;
            for (field, cycle, position) in rows {
                let targets = match position {
                    -1 => &mut result.previous,
                    1 => &mut result.next,
                    _ => &mut result.current,
                };
                targets.fields.push(field);
                targets.cycles.push(cycle);
            }
        }
        Ok(result)
    }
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

fn excluded_labels(clause: &TaskFilterClause) -> Option<&[String]> {
    if clause.negated
        && let [TaskFilterPredicate::Label(TaskNameTest::Any(names))] = clause.any.as_slice()
    {
        return Some(names);
    }
    None
}

// Only typed column and operator choices become SQL.
pub(super) fn apply(query: &mut QueryBuilder<Postgres>, filter: &ResolvedFilter) {
    let terms = filter.filter.clauses();
    let names: Vec<_> = terms
        .iter()
        .filter_map(excluded_labels)
        .flatten()
        .cloned()
        .collect();
    if !names.is_empty() {
        // None of these names may match. One membership lookup can reject them all.
        query.push(" AND NOT ");
        association(
            query,
            |query| {
                query.push(LABEL);
            },
            "l.name",
            &TaskNameTest::Any(names),
        );
    }
    let others = terms
        .iter()
        .filter(|clause| excluded_labels(clause).is_none());
    clauses(query, others, |query, predicate| {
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
                        if let Some(reader) = filter.filter.reader() {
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
            TaskFilterPredicate::Iteration { relative, .. } => {
                filter.iteration(query, relative);
            }
            TaskFilterPredicate::Date { field, test } => {
                date(query, field, test);
            }
        }
    });
}
