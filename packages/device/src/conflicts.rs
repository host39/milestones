//! Rules for independent links that two devices can create without touching a common record.
//! Work from the owner's complete graph. Guests may see only one end of a dependency.

use std::collections::{BTreeSet, HashMap, HashSet};

use milestones_core::{DependencyId, DomainResult, Edit, LabelAssignment, Record};
use uuid::Uuid;

use crate::store::{Data, Store};

/// Link removals have no separate history entry. Reuse the link timestamp so two devices
/// that see the same conflict produce the same tombstone, including its revision and time.
fn removal(record: &Record) -> Edit {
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
                    next.delete(removal(link.record()))?;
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

impl Store {
    /// Stage only changes to this account's own links. The caller either persists them together
    /// or reverts the entire repair on rejection and reads the new versions.
    pub fn reconcile_links(&self, owner: Uuid) -> DomainResult<bool> {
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
            let changed = !assignments.is_empty() || !removed.is_empty();
            for link in assignments {
                data.assignments.set(link.id(), link);
            }
            for id in removed {
                if let Some(edge) = data.dependencies.edit(id) {
                    edge.delete(removal(edge.record()))?;
                }
            }
            Ok(changed)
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
