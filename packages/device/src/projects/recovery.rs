//! Recover the prefix written by older devices when a project deletion stopped mid-upload.
//! Only a private, authenticated project tombstone establishes that deletion was intended.
//! Surviving work goes to a new private project, never back into the old sharing scope.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, Progress, ProjectFields, ProjectHeader, ProjectStatus, ProjectView, Record,
    TaskStatus, WorkParent, stale,
};
use uuid::Uuid;

use crate::rows::{Event, ViewRow};
use crate::store::{Data, Store, is_live};

impl Store {
    /// A task without a readable, live project would silently disappear from an export.
    pub fn orphaned_tasks(&self, owner: Uuid) -> usize {
        self.read(|data| {
            data.work
                .values()
                .filter(|row| {
                    is_live(row.record(), owner)
                        && data.live_project(owner, row.parent.project_id()).is_none()
                })
                .count()
        })
    }

    /// The caller commits the repair in a single encrypted edit. If any project or record
    /// cannot be identified safely, leave it in place for explicit recovery.
    pub fn recover_tasks(&self, owner: Uuid, now: Timestamp) -> DomainResult<usize> {
        let at = Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now);
        self.write(|data| {
            if data
                .spaces
                .iter()
                .any(|space| space.target.is_some() || space.owner != owner)
            {
                return Ok(0);
            }
            let mut groups = BTreeMap::<Uuid, Vec<Uuid>>::new();
            for (id, project) in data.projects.iter() {
                if project.id() == id
                    && project.record().owner() == owner
                    && project.record().is_deleted()
                {
                    groups.insert(id, Vec::new());
                }
            }
            if groups.is_empty() {
                return Ok(0);
            }
            for (id, row) in data.work.iter() {
                if let Some(items) = groups.get_mut(&row.parent.project_id()) {
                    items.push(id);
                }
            }
            let mut latest = BTreeMap::new();
            for event in data.events.values() {
                let previous = latest.entry(event.record).or_insert(event);
                if previous.revision < event.revision {
                    *previous = event;
                }
            }
            let assigned: BTreeSet<_> = data
                .assignments
                .values()
                .map(|link| link.scope().item_id)
                .collect();
            let plans: Vec<_> = groups
                .into_iter()
                .filter_map(|(id, items)| Repair::plan(data, id, items, &latest, &assigned, at))
                .collect();
            let count = plans.iter().map(|plan| plan.live.len()).sum();
            for plan in plans {
                plan.apply(data, owner, at)?;
            }
            Ok(count)
        })
    }
}

struct Repair {
    project: Uuid,
    missing: Vec<Record>,
    live: Vec<Uuid>,
    progress: Progress,
}

impl Repair {
    fn plan(
        data: &Data,
        project: Uuid,
        items: Vec<Uuid>,
        latest: &BTreeMap<Uuid, &Event>,
        assigned: &BTreeSet<Uuid>,
        at: Timestamp,
    ) -> Option<Self> {
        let parent = data.projects.get(project)?.record();
        let mut plan = Self {
            project,
            missing: Vec::new(),
            live: Vec::new(),
            progress: Progress::default(),
        };
        let mut check = |record: &Record| {
            let last = latest.get(&record.id())?;
            if record.updated_at() > at || last.at > record.updated_at() {
                return None;
            }
            let deleted = last.fields.iter().any(|field| field == "deletedAt");
            if last.revision == record.revision()
                && last.at == record.updated_at()
                && deleted == record.is_deleted()
            {
                return Some(());
            }
            // Only the terminal event is inferable, from the stored deletion itself.
            if !deleted
                && record.deleted_at() == parent.deleted_at()
                && last.revision.checked_add(1) == Some(record.revision())
            {
                plan.missing.push(*record);
                return Some(());
            }
            None
        };
        check(parent)?;
        for id in items {
            let row = data.work.get(id)?;
            // Moving these could change a subtask relationship or discard project-specific values.
            if row.id() != id || row.record().owner() != parent.owner() || !row.is_task() {
                return None;
            }
            check(row.record())?;
            if row.is_live() {
                if !row.values.is_empty()
                    || !row.ranks.is_empty()
                    || !row.item.assignees().is_empty()
                    || assigned.contains(&id)
                {
                    return None;
                }
                plan.live.push(id);
                plan.progress.total += 1;
                plan.progress.done += usize::from(row.item.status() == TaskStatus::Done);
            }
        }
        (!plan.live.is_empty() || !plan.missing.is_empty()).then_some(plan)
    }

    fn apply(self, data: &mut Data, owner: Uuid, at: Timestamp) -> DomainResult<()> {
        // Compare and advance the sealed version of the old project, even when only history
        // is missing. Concurrent repairs then conflict instead of adding duplicate events.
        data.projects.edit(self.project).ok_or_else(stale)?;
        for record in self.missing {
            data.log_deleted(&record, owner);
        }
        if self.live.is_empty() {
            return Ok(());
        }
        let fields = ProjectFields {
            title: "Recovered tasks".to_owned(),
            archived: true,
            ..ProjectFields::default()
        };
        let record = Record::new(owner, None, at)?;
        let target = record.id();
        let status = ProjectStatus::Open.after_progress(self.progress);
        let header = ProjectHeader::restore(record, None, fields, status)?;
        data.insert_project(&header, true)?;
        for view in ProjectView::defaults(&header, Default::default())? {
            data.views.set(
                view.id(),
                ViewRow {
                    view,
                    limits: Vec::new(),
                },
            );
        }
        for id in self.live {
            let row = data.work.edit(id).ok_or_else(stale)?;
            let expected_revision = row.record().revision();
            row.item.relocate(Edit {
                id,
                owner,
                actor: owner,
                at,
                expected_revision,
            })?;
            row.parent = WorkParent::Project(target);
            let record = *row.record();
            data.log(&record, owner, &["projectId"]);
        }
        Ok(())
    }
}
