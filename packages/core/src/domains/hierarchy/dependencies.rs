//! Each edge points from the blocker to the blocked item. "Blocked by" reads it in reverse.
//! Only explicit edges participate. Neither containment nor dates add implicit dependencies.
//! Supply the owner's complete graph. The persistence layer must serialize validation and
//! writes in one transaction so concurrent additions cannot jointly introduce a cycle.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use jiff::civil::Date;
use uuid::Uuid;

use crate::{
    DomainError, DomainResult, Edit, Project, Record, Subtask, Task, WorkParent, WorkScope,
};

/// Resolve both endpoints from the current entities before changing an edge.
#[derive(Clone, Copy, Debug)]
pub enum DependencyTarget<'a> {
    Project(&'a Project),
    Task(&'a Task),
    Subtask(&'a Subtask),
}

/// The complete path used to resolve a live endpoint before writing an edge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyScope {
    Project(Uuid),
    Work(WorkScope),
}

impl DependencyScope {
    pub fn project_id(self) -> Uuid {
        match self {
            Self::Project(id) => id,
            Self::Work(work) => work.parent.project_id(),
        }
    }

    pub fn target(self) -> DependencyId {
        match self {
            Self::Project(id) => DependencyId::Project(id),
            Self::Work(work) => match work.parent {
                WorkParent::Project(_) => DependencyId::Task(work.item_id),
                WorkParent::Task { .. } => DependencyId::Subtask(work.item_id),
            },
        }
    }
}

/// The item identity retained by an edge after validation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum DependencyId {
    Project(Uuid),
    Task(Uuid),
    Subtask(Uuid),
}

impl DependencyTarget<'_> {
    fn resolve(self, owner: Uuid) -> DomainResult<DependencyId> {
        let (record, id) = match self {
            Self::Project(item) => (item.record(), DependencyId::Project(item.id())),
            Self::Task(item) => (item.record(), DependencyId::Task(item.id())),
            Self::Subtask(item) => (item.record(), DependencyId::Subtask(item.id())),
        };
        record.require_live(owner)?;
        Ok(id)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Dependency {
    record: Record,
    blocker: DependencyId,
    blocked: DependencyId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyScheduleWarning {
    pub dependency: Dependency,
    pub blocker_finish: Date,
    pub blocked_start: Date,
}

impl DependencyScheduleWarning {
    pub fn new(
        dependency: Dependency,
        blocker_finish: Option<Date>,
        blocked_start: Option<Date>,
    ) -> Option<Self> {
        let (blocker_finish, blocked_start) = (blocker_finish?, blocked_start?);
        (blocked_start < blocker_finish).then_some(Self {
            dependency,
            blocker_finish,
            blocked_start,
        })
    }
}

impl Dependency {
    pub fn new(
        record: Record,
        blocker: DependencyTarget<'_>,
        blocked: DependencyTarget<'_>,
        existing: &[Self],
    ) -> DomainResult<Self> {
        Self::link(
            record,
            blocker.resolve(record.owner())?,
            blocked.resolve(record.owner())?,
            existing,
        )
    }

    pub fn restore(
        record: Record,
        blocker: DependencyId,
        blocked: DependencyId,
    ) -> DomainResult<Self> {
        if blocker == blocked {
            return Err(DomainError::validation("An item cannot block itself."));
        }
        Ok(Self {
            record,
            blocker,
            blocked,
        })
    }

    /// For storage adapters that have resolved both live endpoints under lock.
    pub fn link(
        record: Record,
        blocker: DependencyId,
        blocked: DependencyId,
        existing: &[Self],
    ) -> DomainResult<Self> {
        record.require_live(record.owner())?;
        let edge = Self::restore(record, blocker, blocked)?;
        edge.validate(existing, None)?;
        Ok(edge)
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
    }

    pub fn blocker(&self) -> DependencyId {
        self.blocker
    }

    pub fn blocked(&self) -> DependencyId {
        self.blocked
    }

    /// The previous edge may be detached or present in the supplied snapshot.
    pub fn update(
        &mut self,
        edit: Edit,
        blocker: DependencyTarget<'_>,
        blocked: DependencyTarget<'_>,
        existing: &[Self],
    ) -> DomainResult<()> {
        self.retarget(
            edit,
            blocker.resolve(edit.owner)?,
            blocked.resolve(edit.owner)?,
            existing,
        )
    }

    /// Use the current edge and owner graph from the same locked snapshot.
    pub fn retarget(
        &mut self,
        edit: Edit,
        blocker: DependencyId,
        blocked: DependencyId,
        existing: &[Self],
    ) -> DomainResult<()> {
        let changed = self.blocker != blocker || self.blocked != blocked;
        let next = Self::restore(self.record.checked(edit, changed)?, blocker, blocked)?;
        next.validate(existing, Some(self))?;
        *self = next;
        Ok(())
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }

    fn validate(&self, existing: &[Self], previous: Option<&Self>) -> DomainResult<()> {
        let mut outgoing: HashMap<DependencyId, Vec<DependencyId>> = HashMap::new();
        for edge in existing {
            if edge.record.owner() != self.record.owner() {
                return Err(DomainError::forbidden(
                    "The dependencies belong to different accounts.",
                ));
            }
            if edge.record.id() == self.record.id() {
                if previous == Some(edge) {
                    continue;
                }
                return Err(DomainError::validation(
                    "The dependency ID is already in use.",
                ));
            }
            if edge.record.is_deleted() {
                continue;
            }
            if edge.blocker == self.blocker && edge.blocked == self.blocked {
                return Err(DomainError::validation("This dependency already exists."));
            }
            outgoing.entry(edge.blocker).or_default().push(edge.blocked);
        }

        // Adding A → B creates a cycle exactly when B already reaches A.
        let mut pending = vec![self.blocked];
        let mut seen = HashSet::new();
        while let Some(item) = pending.pop() {
            if item == self.blocker {
                return Err(DomainError::validation(
                    "This dependency would create a cycle.",
                ));
            }
            if seen.insert(item)
                && let Some(items) = outgoing.get(&item)
            {
                pending.extend(items.iter().copied());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::Timestamp;

    fn project(name: &str) -> DomainResult<Project> {
        Project::new(Record::sample(), name, None)
    }

    #[test]
    fn finish_to_start_requires_two_dates_and_a_strict_overlap() -> DomainResult<()> {
        let edge = Dependency::restore(
            Record::sample(),
            DependencyId::Project(Uuid::from_u128(1)),
            DependencyId::Task(Uuid::from_u128(2)),
        )?;
        let day = jiff::civil::date(2028, 2, 29);
        let next = jiff::civil::date(2028, 3, 1);
        let warning = DependencyScheduleWarning::new(edge.clone(), Some(next), Some(day));
        assert_eq!(
            warning,
            Some(DependencyScheduleWarning {
                dependency: edge.clone(),
                blocker_finish: next,
                blocked_start: day,
            })
        );
        for (finish, start) in [
            (Some(day), Some(day)),
            (Some(day), Some(next)),
            (None, Some(day)),
            (Some(day), None),
        ] {
            assert!(DependencyScheduleWarning::new(edge.clone(), finish, start).is_none());
        }
        Ok(())
    }

    #[test]
    fn directions_are_canonical_across_projects_tasks_and_leaves() -> DomainResult<()> {
        let mut launch = project("Launch")?;
        let task = launch.add_task(launch.record().edit(), None, "Review")?;
        launch.add_subtask(launch.edit(task), None, "Read draft")?;
        let release = project("Release")?;
        let draft = DependencyTarget::Subtask(&launch.tasks()[0].subtasks()[0]);
        let review = DependencyTarget::Task(&launch.tasks()[0]);
        let ship = DependencyTarget::Project(&release);
        let first = Dependency::new(Record::sample(), draft, review, &[])?;
        assert_eq!(
            first.blocker(),
            DependencyId::Subtask(launch.tasks()[0].subtasks()[0].id())
        );
        assert_eq!(first.blocked(), DependencyId::Task(task));
        let mut edges = vec![first];
        assert!(Dependency::new(Record::sample(), draft, draft, &edges).is_err());
        assert!(Dependency::new(Record::sample(), draft, review, &edges).is_err());
        assert!(Dependency::new(Record::sample(), review, draft, &edges).is_err());
        edges.push(Dependency::new(Record::sample(), review, ship, &edges)?);
        assert!(Dependency::new(Record::sample(), ship, draft, &edges).is_err());
        let shortcut = Dependency::new(Record::sample(), draft, ship, &edges)?;
        assert_eq!(shortcut.blocked(), DependencyId::Project(release.id()));
        Ok(())
    }

    #[test]
    fn cycle_detection_handles_long_chains_without_recursion() -> DomainResult<()> {
        let first = project("Start")?;
        let mut last = project("Next")?;
        let mut edges = vec![Dependency::new(
            Record::sample(),
            DependencyTarget::Project(&first),
            DependencyTarget::Project(&last),
            &[],
        )?];
        // Every destination is fresh, so each fixture edge can be built independently.
        for _ in 1..10_000 {
            let next = project("Next")?;
            edges.push(Dependency::new(
                Record::sample(),
                DependencyTarget::Project(&last),
                DependencyTarget::Project(&next),
                &[],
            )?);
            last = next;
        }
        assert!(
            Dependency::new(
                Record::sample(),
                DependencyTarget::Project(&last),
                DependencyTarget::Project(&first),
                &edges,
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn updates_exclude_only_the_previous_edge_and_preserve_state_on_failure() -> DomainResult<()> {
        let first = project("First")?;
        let second = project("Second")?;
        let third = project("Third")?;
        let first = DependencyTarget::Project(&first);
        let second = DependencyTarget::Project(&second);
        let third = DependencyTarget::Project(&third);
        let mut edge = Dependency::new(Record::sample(), first, second, &[])?;
        let original = edge.clone();
        let existing = std::slice::from_ref(&original);
        edge.update(edge.record().edit(), first, second, existing)?;
        assert_eq!(edge, original);
        edge.update(edge.record().edit(), second, first, existing)?;
        assert_eq!(edge.record().revision(), 2);
        let before = edge.clone();
        let others = [
            Dependency::new(Record::sample(), second, third, &[])?,
            Dependency::new(Record::sample(), third, first, &[])?,
        ];
        assert!(
            edge.update(edge.record().edit(), first, second, &others)
                .is_err()
        );
        assert!(
            edge.update(edge.record().edit(), third, first, &others)
                .is_err()
        );
        assert!(
            edge.update(original.record().edit(), second, first, &others)
                .is_err()
        );
        assert!(
            edge.update(edge.record().edit(), second, first, existing)
                .is_err()
        );
        assert_eq!(edge, before);
        edge.update(edge.record().edit(), first, second, &[])?;
        assert_eq!(edge.record().revision(), 3);
        Ok(())
    }

    #[test]
    fn tombstones_free_the_pair_but_reserve_the_old_record_id() -> DomainResult<()> {
        let first = project("First")?;
        let second = project("Second")?;
        let first = DependencyTarget::Project(&first);
        let second = DependencyTarget::Project(&second);
        let original = Record::sample();
        let mut old = Dependency::new(original, first, second, &[])?;
        old.delete(old.record().edit())?;
        assert!(old.update(old.record().edit(), second, first, &[]).is_err());
        let existing = std::slice::from_ref(&old);
        assert!(Dependency::new(original, first, second, existing).is_err());
        let replacement = Dependency::new(Record::sample(), first, second, existing)?;
        assert_ne!(replacement.record().id(), original.id());
        assert!(old.record().is_deleted());
        Dependency::new(Record::sample(), second, first, existing)?;
        Ok(())
    }

    #[test]
    fn endpoints_must_be_live_and_belong_to_the_edge_owner() -> DomainResult<()> {
        let owner = Record::sample();
        let foreign = Record::new(Uuid::from_u128(2), None, Timestamp::UNIX_EPOCH)?;
        let other = Project::new(foreign, "Other", None)?;
        let mut local = project("Local")?;
        let work = local.add_task(local.record().edit(), None, "Work")?;
        local.add_subtask(local.edit(work), None, "Step")?;
        let target = project("Target")?;
        let target = DependencyTarget::Project(&target);
        let outsider = DependencyTarget::Project(&other);
        assert!(Dependency::new(owner, outsider, target, &[]).is_err());
        assert!(Dependency::new(owner, target, outsider, &[]).is_err());
        let mut edge = Dependency::new(owner, DependencyTarget::Project(&local), target, &[])?;
        local.delete(local.record().edit())?;
        for deleted in [
            DependencyTarget::Project(&local),
            DependencyTarget::Task(&local.tasks()[0]),
            DependencyTarget::Subtask(&local.tasks()[0].subtasks()[0]),
        ] {
            assert!(Dependency::new(Record::sample(), target, deleted, &[]).is_err());
            assert!(
                edge.update(edge.record().edit(), deleted, target, &[])
                    .is_err()
            );
        }
        assert_eq!(*edge.record(), owner);
        Ok(())
    }
}
