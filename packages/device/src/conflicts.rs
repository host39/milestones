//! Repairs for crossed edits in separate records using the owner's complete planning graph.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use milestones_core::{
    DependencyId, DomainResult, Edit, FieldType, FieldValue, LabelAssignment, Record, WipLane,
};
use uuid::Uuid;

use crate::rows::{ViewRow, WorkRow};
use crate::store::{Data, Store, advance, is_live};
use crate::work::with_record;

/// Keep the edit time repeatable across devices that see the same record.
fn observed_edit(record: &Record) -> Edit {
    Edit {
        id: record.id(),
        owner: record.owner(),
        actor: record.owner(),
        expected_revision: record.revision(),
        at: record.updated_at(),
    }
}

impl Data {
    /// Apply the same rule as a task move: a local label stays in its project, whereas an
    /// account-wide label travels with the task. IDs in the table are in ascending order.
    fn crossed_assignments(&self, owner: Uuid) -> DomainResult<Vec<LabelAssignment>> {
        let mut pairs = HashSet::new();
        let mut changes = Vec::new();
        for (id, link) in self.assignments.iter() {
            if link.id() != id
                || link.record().owner() != owner
                || link.record().revision() == i64::MAX
            {
                continue;
            }
            let mut scope = link.scope();
            let Some(work) = self.work.get(scope.item_id) else {
                continue;
            };
            let Some(label) = self.labels.get(link.label_id()) else {
                continue;
            };
            if work.record().owner() != owner
                || label.record().owner() != owner
                || work.id() != scope.item_id
                || label.id() != link.label_id()
            {
                continue;
            }
            scope.parent = work.parent;
            let project = scope.parent.project_id();
            let remove = !link.record().is_deleted()
                && (work.record().is_deleted()
                    || label.record().is_deleted()
                    || label.scope().require_project(project).is_err()
                    || !pairs.insert((scope.item_id, label.id())));
            if remove || scope != link.scope() {
                let mut next = LabelAssignment::new(*link.record(), scope, link.label_id());
                if remove {
                    next.delete(observed_edit(link.record()))?;
                }
                changes.push(next);
            }
        }
        Ok(changes)
    }
}

/// Keep the lowest ID for each pair. A deterministic depth-first traversal then drops
/// links back to a node on the current path. Both roots and children follow edge ID order.
/// Use a stack for long chains and visit each link once, including in a dense graph.
fn crossed_dependencies(
    edges: impl Iterator<Item = (Uuid, DependencyId, DependencyId)>,
) -> BTreeSet<Uuid> {
    let mut remove = BTreeSet::new();
    let mut pairs = HashSet::new();
    let mut roots = Vec::new();
    let mut outgoing: HashMap<_, Vec<_>> = HashMap::new();
    for (id, from, to) in edges {
        if pairs.insert((from, to)) {
            roots.push(from);
            outgoing.entry(from).or_default().push((id, to));
        } else {
            remove.insert(id);
        }
    }

    let mut active = HashSet::new();
    let mut stack = Vec::new();
    for root in roots {
        let Some(edges) = outgoing.remove(&root) else {
            continue;
        };
        active.insert(root);
        stack.push((root, edges.into_iter()));
        while let Some((node, edges)) = stack.last_mut() {
            let Some((id, to)) = edges.next() else {
                active.remove(node);
                stack.pop();
                continue;
            };
            if active.contains(&to) {
                remove.insert(id);
            } else if let Some(children) = outgoing.remove(&to) {
                active.insert(to);
                stack.push((to, children.into_iter()));
            }
        }
    }
    remove
}

/// Live choice references the owner saw on this device before receiving a newer field.
#[derive(Default)]
pub struct ObservedOptions(BTreeMap<(Uuid, Uuid, Uuid), i64>);

impl Data {
    fn observe_option(
        &self,
        observed: &mut ObservedOptions,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
        option: Uuid,
    ) {
        if let Some(row) = self.live_field(owner, project, field)
            && row.field.id() == field
            && row.field.field_type() == FieldType::SingleSelect
            && row.has_option(option)
        {
            observed
                .0
                .insert((project, field, option), row.record().revision());
        }
    }

    fn option_retired(
        &self,
        observed: &ObservedOptions,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
        option: Uuid,
    ) -> bool {
        self.live_field(owner, project, field).is_some_and(|row| {
            row.field.id() == field
                && row.field.field_type() == FieldType::SingleSelect
                && !row.has_option(option)
                && (observed
                    .0
                    .get(&(project, field, option))
                    .is_some_and(|revision| row.record().revision() > *revision)
                    || row.retired.iter().any(|retired| retired.id == option))
        })
    }

    fn crossed_task_options(
        &self,
        owner: Uuid,
        observed: &ObservedOptions,
    ) -> DomainResult<Vec<WorkRow>> {
        let mut changes = Vec::new();
        for (id, task) in self.work.iter() {
            if task.id() != id || !task.is_task() || !repairable(task.record(), owner) {
                continue;
            }
            let project = task.parent.project_id();
            let retired: Vec<_> = task
                .values
                .iter()
                .filter_map(|(&field, value)| {
                    let FieldValue::SingleSelect(option) = value else {
                        return None;
                    };
                    self.option_retired(observed, owner, project, field, *option)
                        .then_some(field)
                })
                .collect();
            if !retired.is_empty() {
                let mut next = task.clone();
                let record = advance(task.record(), task.record().updated_at())?;
                next.item = with_record(&task.item, record)?;
                for field in retired {
                    next.values.remove(&field);
                }
                changes.push(next);
            }
        }
        Ok(changes)
    }

    fn crossed_limit_options(
        &self,
        owner: Uuid,
        observed: &ObservedOptions,
    ) -> DomainResult<Vec<ViewRow>> {
        let mut changes = Vec::new();
        for (id, row) in self.views.iter() {
            if row.view.id() != id || !repairable(row.record(), owner) {
                continue;
            }
            let Some(field) = row.view.board_column_field_id() else {
                continue;
            };
            let project = row.view.project_id();
            let limits: Vec<_> = row
                .limits
                .iter()
                .copied()
                .filter(|limit| {
                    !matches!(limit.lane, WipLane::SingleSelect(option)
                    if self.option_retired(observed, owner, project, field, option))
                })
                .collect();
            if limits.len() != row.limits.len() {
                let mut view = row.view.clone();
                view.advance_revision(observed_edit(row.record()))?;
                changes.push(ViewRow { view, limits });
            }
        }
        Ok(changes)
    }
}

fn repairable(record: &Record, owner: Uuid) -> bool {
    is_live(record, owner) && record.revision() < i64::MAX
}

impl Store {
    /// Evidence stays in memory on the device. Only choices referenced by live work or limits
    /// are needed, and a fresh device starts without these observations.
    pub fn observed_options(&self, owner: Uuid) -> ObservedOptions {
        self.read(|data| {
            let mut observed = ObservedOptions::default();
            for work in data
                .work
                .values()
                .filter(|work| work.is_task() && is_live(work.record(), owner))
            {
                for (&field, value) in &work.values {
                    if let FieldValue::SingleSelect(option) = value {
                        data.observe_option(
                            &mut observed,
                            owner,
                            work.parent.project_id(),
                            field,
                            *option,
                        );
                    }
                }
            }
            for row in data
                .views
                .values()
                .filter(|row| is_live(row.record(), owner))
            {
                if let Some(field) = row.view.board_column_field_id() {
                    for limit in &row.limits {
                        if let WipLane::SingleSelect(option) = limit.lane {
                            data.observe_option(
                                &mut observed,
                                owner,
                                row.view.project_id(),
                                field,
                                option,
                            );
                        }
                    }
                }
            }
            observed
        })
    }

    /// The caller persists these owner-scoped changes together or reverts them on rejection.
    pub fn reconcile_crossed_edits(
        &self,
        owner: Uuid,
        observed: &ObservedOptions,
    ) -> DomainResult<bool> {
        self.write(|data| {
            let assignments = data.crossed_assignments(owner)?;
            let edges = data
                .edges(owner)
                .filter(|edge| {
                    edge.record().revision() < i64::MAX
                        && data.dependencies.get(edge.id()) == Some(*edge)
                })
                .map(|edge| (edge.id(), edge.blocker(), edge.blocked()));
            let removed = crossed_dependencies(edges);
            let work = data.crossed_task_options(owner, observed)?;
            let views = data.crossed_limit_options(owner, observed)?;
            let changed = !assignments.is_empty()
                || !removed.is_empty()
                || !work.is_empty()
                || !views.is_empty();
            for link in assignments {
                data.assignments.set(link.id(), link);
            }
            for id in removed {
                if let Some(edge) = data.dependencies.edit(id) {
                    edge.delete(observed_edit(edge.record()))?;
                }
            }
            for task in work {
                data.log(task.record(), owner, &["customFields"]);
                data.work.set(task.id(), task);
            }
            for view in views {
                data.views.set(view.view.id(), view);
            }
            Ok(data.detach_crossed_projects(owner)? || changed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_an_acyclic_diamond_and_removes_duplicates_and_back_edges() {
        let [a, b, c, d] = [1, 2, 3, 4].map(|id| DependencyId::Project(Uuid::from_u128(id)));
        let pairs = [(a, b), (b, d), (a, c), (c, d), (d, a), (b, d), (c, a)];
        let links = pairs
            .into_iter()
            .zip(1..)
            .map(|((from, to), id)| (Uuid::from_u128(id), from, to));
        assert_eq!(
            crossed_dependencies(links),
            [5, 6, 7].map(Uuid::from_u128).into()
        );
    }

    #[test]
    fn long_chains_do_not_recurse() {
        let task = |id| DependencyId::Task(Uuid::from_u128(id));
        let chain = (1..=10_000).map(|id| (Uuid::from_u128(id), task(id), task(id + 1)));
        assert!(crossed_dependencies(chain).is_empty());
    }
}
