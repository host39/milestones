use std::cmp::Ordering;
use std::collections::HashMap;

use jiff::civil::Date;
use milestones_core::{
    AssigneeTest, DomainError, DomainResult, FieldType, FieldValue, FilterClause, Iteration,
    Shared, TaskComparison, TaskDateField, TaskDateTest, TaskFilter, TaskFilterPredicate,
    TaskIteration, TaskNameTest,
};
use uuid::Uuid;

use crate::rows::WorkRow;
use crate::store::{Data, is_live};

/// Every clause must match, and a clause with any of its alternatives.
pub(crate) fn clauses_match<P>(clauses: &[FilterClause<P>], matches: impl Fn(&P) -> bool) -> bool {
    clauses
        .iter()
        .all(|clause| clause.any.iter().any(&matches) != clause.negated)
}

fn compare(comparison: TaskComparison, order: Option<Ordering>) -> bool {
    order.is_some_and(|order| match comparison {
        TaskComparison::Equal => order.is_eq(),
        TaskComparison::Less => order.is_lt(),
        TaskComparison::LessOrEqual => order.is_le(),
        TaskComparison::Greater => order.is_gt(),
        TaskComparison::GreaterOrEqual => order.is_ge(),
    })
}

pub(crate) fn name_matches<'a>(
    test: &TaskNameTest,
    names: impl IntoIterator<Item = &'a str>,
) -> bool {
    let mut names = names.into_iter();
    match test {
        TaskNameTest::Present(present) => names.next().is_some() == *present,
        TaskNameTest::Any(any) => names.any(|name| any.iter().any(|wanted| wanted == name)),
    }
}

/// An unset value matches no comparison.
pub(crate) fn date_matches(test: TaskDateTest, value: Option<Date>) -> bool {
    match test {
        TaskDateTest::Present(present) => value.is_some() == present,
        TaskDateTest::Compare { comparison, date } => {
            compare(comparison, value.map(|value| value.cmp(&date)))
        }
    }
}

fn number_matches(comparison: TaskComparison, wanted: f64, value: Option<f64>) -> bool {
    compare(
        comparison,
        value.and_then(|value| value.partial_cmp(&wanted)),
    )
}

fn iteration_at(iterations: &[Iteration], relative: TaskIteration, today: Date) -> Option<Uuid> {
    let mut ordered = iterations.iter();
    match relative {
        TaskIteration::Current => {
            ordered.find(|item| item.first_date <= today && item.last_date >= today)
        }
        TaskIteration::Next => ordered.find(|item| item.first_date > today),
        TaskIteration::Previous => ordered.rfind(|item| item.last_date < today),
    }
    .map(|item| item.id)
}

/// A filter with everything it looks up outside of the tasks, for one project.
pub(crate) struct Matcher<'a> {
    data: &'a Data,
    filter: &'a TaskFilter,
    goal: Option<&'a str>,
    /// Label names by work item, only when the filter asks for labels.
    labels: HashMap<Uuid, Vec<&'a str>>,
}

impl Data {
    pub fn matcher<'a>(
        &'a self,
        owner: Uuid,
        project: Uuid,
        filter: &'a TaskFilter,
    ) -> Matcher<'a> {
        let mut labels: HashMap<Uuid, Vec<&str>> = HashMap::new();
        let uses_labels = filter
            .clauses()
            .iter()
            .flat_map(|clause| &clause.any)
            .any(|predicate| matches!(predicate, TaskFilterPredicate::Label(_)));
        if uses_labels {
            for row in self.assignments.values().filter(|row| {
                is_live(row.record(), owner) && row.scope().parent.project_id() == project
            }) {
                if let Some(label) = self.labels.get(row.label_id()).filter(|label| {
                    is_live(label.record(), owner)
                        && label.scope().project_id().is_none_or(|id| id == project)
                }) {
                    labels
                        .entry(row.scope().item_id)
                        .or_default()
                        .push(label.name());
                }
            }
        }
        Matcher {
            data: self,
            filter,
            goal: self
                .live_project(owner, project)
                .and_then(|row| row.header.goal_id())
                .filter(|&id| {
                    filter
                        .reader()
                        .is_none_or(|reader| self.access(reader, Shared::Goal(id)).is_some())
                })
                .and_then(|id| self.live_goal(owner, id))
                .map(|goal| goal.title()),
            labels,
        }
    }

    /// Filters name fields by ID: each must still be there with its type.
    pub fn require_filter_fields(&self, project: Uuid, filter: &TaskFilter) -> DomainResult<()> {
        let missing: Vec<FieldType> = filter
            .field_references()
            .filter(|(id, kind)| {
                self.fields.get(*id).is_none_or(|row| {
                    row.record().is_deleted()
                        || row.field.project_id() != project
                        || row.field.field_type() != *kind
                })
            })
            .map(|(_, kind)| kind)
            .collect();
        for (kind, name) in [(FieldType::Number, "Number"), (FieldType::Date, "Date")] {
            if missing.contains(&kind) {
                return Err(DomainError::validation(format!(
                    "Choose live {name} fields from this project."
                ))
                .with_field("filter"));
            }
        }
        Ok(())
    }
}

impl Matcher<'_> {
    pub fn matches(&self, row: &WorkRow) -> bool {
        clauses_match(self.filter.clauses(), |predicate| {
            self.predicate(row, predicate)
        })
    }

    fn predicate(&self, row: &WorkRow, predicate: &TaskFilterPredicate) -> bool {
        let details = &row.item.fields().details;
        let points = details.estimate.map(|estimate| estimate.points());
        match *predicate {
            TaskFilterPredicate::Label(ref test) => {
                let names = self.labels.get(&row.id()).into_iter().flatten().copied();
                name_matches(test, names)
            }
            TaskFilterPredicate::Goal(ref test) => name_matches(test, self.goal),
            TaskFilterPredicate::Assignee(ref test) => self.assignee(row, test),
            TaskFilterPredicate::Status(status) => row.item.status() == status,
            TaskFilterPredicate::Priority(priority) => details.priority == priority,
            TaskFilterPredicate::EstimatePresent(present) => points.is_some() == present,
            TaskFilterPredicate::Estimate { comparison, value } => {
                number_matches(comparison, value, points)
            }
            TaskFilterPredicate::Number {
                field,
                comparison,
                value,
            } => {
                let number = match row.values.get(&field) {
                    Some(FieldValue::Number(number)) => Some(*number),
                    _ => None,
                };
                number_matches(comparison, value, number)
            }
            TaskFilterPredicate::Iteration { relative, today } => {
                self.iteration(row, relative, today)
            }
            TaskFilterPredicate::Date { field, test } => {
                let date = match field {
                    TaskDateField::Start => details.schedule.start(),
                    TaskDateField::Due => details.schedule.end(),
                    TaskDateField::Custom(id) => row.date_value(id),
                };
                date_matches(test, date)
            }
        }
    }

    fn assignee(&self, row: &WorkRow, test: &AssigneeTest) -> bool {
        let assignees = row.item.assignees();
        match test {
            AssigneeTest::Me => false,
            AssigneeTest::Present(present) => assignees.is_empty() != *present,
            AssigneeTest::Account(account) => assignees.contains(account),
            AssigneeTest::Username(name) => self
                .data
                .people
                .get(&name.to_lowercase())
                .is_some_and(|account| assignees.contains(account)),
        }
    }

    fn iteration(&self, row: &WorkRow, relative: TaskIteration, today: Date) -> bool {
        row.values.iter().any(|(field, value)| {
            let FieldValue::Iteration(assigned) = value else {
                return false;
            };
            self.data
                .fields
                .get(*field)
                .filter(|field| !field.record().is_deleted())
                .and_then(|field| iteration_at(&field.iterations, relative, today))
                == Some(*assigned)
        })
    }
}
