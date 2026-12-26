use std::collections::HashSet;

use jiff::Timestamp;
use milestones_core::domains::taskies::{
    MAX_PUSH, PairedLabel, PairedTaskCreate, PlanningEdit, PullRecord, ReferencePush, Rejected,
    TaskiesFeed, TimeImport, cursor,
};
use milestones_core::{
    ActivitySource, AppLink, AppLinks, DomainError, DomainResult, Edit, LabelAssignment, LinkApp,
    LinkChange, Record, WorkFields, WorkHeader, WorkParent, WorkScope, stale, validate_create,
    validate_save,
};
use uuid::Uuid;

use crate::rows::WorkRow;
use crate::store::{Data, Store, is_live};
use crate::taskies::details::ImportedTime;
use crate::taskies::{Positions, TaskiesOutcome, TaskiesScope, row};
use crate::work::with_record;

pub enum TaskiesChange {
    Create(PairedTaskCreate),
    Label(PairedLabel),
    Time(TimeImport),
    Push(Vec<ReferencePush>, Option<Uuid>),
}

fn clock() -> DomainResult<Timestamp> {
    Timestamp::from_microsecond(Timestamp::now().as_microsecond())
        .map_err(|error| DomainError::internal("device.taskies.clock", error))
}

fn edit(record: &Record, at: Timestamp) -> Edit {
    Edit {
        id: record.id(),
        owner: record.owner(),
        actor: record.owner(),
        expected_revision: record.revision(),
        at: at.max(record.updated_at()),
    }
}

impl Store {
    pub fn taskies_write(
        &self,
        owner: Uuid,
        after: i64,
        feed: &TaskiesFeed,
        change: &TaskiesChange,
    ) -> DomainResult<TaskiesOutcome> {
        self.write(|data| {
            let positions = data.positions(owner, feed);
            let mut outcome = TaskiesOutcome {
                scope: None,
                accepted: Vec::new(),
                rejected: Vec::new(),
                label: false,
            };
            match change {
                TaskiesChange::Create(input) => {
                    data.create_linked(owner, input)?;
                    outcome.accepted.push(input.id);
                }
                TaskiesChange::Label(input) => {
                    data.pair_label(owner, &positions, input)?;
                    outcome.label = input.assign_project.is_none();
                    outcome.accepted.push(if outcome.label {
                        input.label
                    } else {
                        input.task
                    });
                }
                TaskiesChange::Time(input) => {
                    data.import_time(owner, &positions, input)?;
                    outcome.accepted.push(input.task);
                }
                TaskiesChange::Push(changes, task) => {
                    if after > positions.values().copied().max().unwrap_or_default() {
                        return Err(DomainError::validation(
                            "The sync cursor is ahead of this account.",
                        ));
                    }
                    validate_push(changes, *task)?;
                    outcome.scope = Some(task.map_or(TaskiesScope::Account, TaskiesScope::Task));
                    for change in changes {
                        let current = task_id(change).and_then(|id| {
                            let seq = *positions.get(&("work", id))?;
                            row(data, owner, TaskiesScope::Task(id), "work", id, seq)
                        });
                        if let Some(record) = current {
                            if change.base != Some(record.sequence) || record.fields.is_none() {
                                outcome.rejected.push(Rejected::Conflict(Box::new(record)));
                                continue;
                            }
                            if data.apply_push(owner, change, &record)? {
                                outcome.accepted.push(record.id);
                                continue;
                            }
                        }
                        outcome.rejected.push(Rejected::Invalid {
                            kind: change.kind.clone(),
                            id: change.id.clone(),
                        });
                    }
                }
            }
            for event in data.events.touched() {
                if let Some(event) = data.events.edit(event) {
                    event.source = Some(ActivitySource::Taskies);
                }
            }
            Ok(outcome)
        })
    }
}

fn task_id(change: &ReferencePush) -> Option<Uuid> {
    let id = Uuid::parse_str(&change.id).ok()?;
    (change.kind == "tasks" && id.to_string() == change.id).then_some(id)
}

fn scoped(change: &ReferencePush) -> bool {
    change.title_for.is_some()
        || change.notes_for.is_some()
        || change.completion_for.is_some()
        || change.planning_for.is_some()
        || change.deletion_for.is_some()
}

fn validate_push(changes: &[ReferencePush], task: Option<Uuid>) -> DomainResult<()> {
    if !(1..=MAX_PUSH).contains(&changes.len()) {
        return Err(DomainError::validation(
            "Send between one and 20 reference changes.",
        ));
    }
    let mut seen = HashSet::new();
    if changes
        .iter()
        .any(|change| !seen.insert((&change.kind, &change.id)))
    {
        return Err(DomainError::validation(
            "Send each sync record only once per request.",
        ));
    }
    if task.is_some() && (changes.len() != 1 || task_id(&changes[0]) != task) {
        return Err(DomainError::validation(
            "The sync change must match the selected task.",
        ));
    }
    if task.is_none() && changes.iter().any(scoped) {
        return Err(DomainError::validation(
            "Select one task for the scoped sync change.",
        ));
    }
    Ok(())
}

impl Data {
    fn create_linked(&mut self, owner: Uuid, input: &PairedTaskCreate) -> DomainResult<()> {
        self.active_project(owner, input.project)?;
        let parent = WorkParent::Project(input.project);
        if input.reference.app() != LinkApp::Taskies {
            return Err(DomainError::validation(
                "Use the selected Taskies reference.",
            ));
        }
        if self.require_new_id(input.id).is_err() {
            if self
                .live_work(
                    owner,
                    WorkScope {
                        parent,
                        item_id: input.id,
                    },
                )
                .is_some()
                && self.paired(input.id, &input.reference)
                && self.events.values().any(|event| {
                    event.record == input.id
                        && event.actor == owner
                        && event.revision == 1
                        && event.source == Some(ActivitySource::Taskies)
                        && event.fields.iter().any(|field| field == "links")
                })
            {
                return Ok(());
            }
            return Err(DomainError::business_rule(
                "This imported task ID already belongs to a different or deleted record.",
                "PAIRED_CREATE_CONFLICT",
            ));
        }
        let edit = edit(self.parent(owner, parent)?, clock()?);
        let record = Record::new(owner, Some(input.id), edit.at)?;
        validate_create(owner, &record, "work item")?;
        let item = WorkHeader::new(
            record,
            WorkFields {
                title: input.title.clone(),
                ..Default::default()
            },
        )?;
        if item.fields().title != input.title {
            return Err(DomainError::validation(
                "Enter a title that Milestones can preserve.",
            ));
        }
        let mut links = AppLinks::default();
        links.insert(input.reference.clone())?;
        self.work.set(input.id, WorkRow::new(parent, item));
        self.replace_links(input.id, links);
        self.taskies_detail(input.id, &input.reference)?.accepted = Some(edit.at);
        self.log(&record, owner, &["title", "links"]);
        self.advance_parent(parent, edit)
    }

    fn task_edit(&self, owner: Uuid, id: Uuid) -> DomainResult<(WorkParent, Edit)> {
        let row = self
            .work
            .get(id)
            .filter(|row| is_live(row.record(), owner))
            .ok_or_else(stale)?;
        self.active_project(owner, row.parent.project_id())?;
        let at = clock()?.max(self.parent(owner, row.parent)?.updated_at());
        Ok((row.parent, edit(row.record(), at)))
    }

    fn revise_links(&mut self, edit: Edit, link: Option<&AppLink>) -> DomainResult<()> {
        let row = self.work.edit(edit.id).ok_or_else(stale)?;
        let next = row.record().advance_revision(edit)?;
        row.item = with_record(&row.item, next)?;
        row.links = AppLinks::default();
        self.log(&next, edit.owner, &["links"]);
        if let Some(link) = link {
            self.taskies_detail(edit.id, link)?.accepted = Some(edit.at);
        }
        Ok(())
    }

    fn apply_push(
        &mut self,
        owner: Uuid,
        change: &ReferencePush,
        current: &PullRecord,
    ) -> DomainResult<bool> {
        let id = current.id;
        let (parent, edit) = self.task_edit(owner, id)?;
        if !scoped(change) {
            let Some(delta) = change.change(current) else {
                return Ok(false);
            };
            let mut links = self
                .work_links
                .get(id)
                .map(|row| row.links.clone())
                .unwrap_or_default();
            let added = match delta {
                LinkChange::Add(link) => {
                    links.insert(link.clone())?;
                    Some(link)
                }
                LinkChange::Remove(link) => {
                    links.unlink(&link);
                    None
                }
            };
            self.replace_links(id, links);
            self.revise_links(edit, added.as_ref())?;
            return Ok(true);
        }
        if let Some((link, summary)) = change.recurrence(current) {
            let entry = self.taskies_detail(id, link)?;
            if entry
                .recurrence
                .as_ref()
                .is_none_or(|old| summary.version > old.version)
            {
                entry.recurrence = Some(summary);
                self.revise_links(edit, Some(link))?;
            }
            return Ok(true);
        }
        let mut item = self.work.get(id).ok_or_else(stale)?.item.clone();
        let mut fields = item.fields().clone();
        let mut status = item.status();
        let link = if let Some((title, link)) = change.title(current).zip(change.title_for.as_ref())
        {
            fields.title = title;
            link
        } else if let Some((notes, link)) = change.notes(current).zip(change.notes_for.as_ref()) {
            fields.details.description = notes;
            link
        } else if let Some((plan, link)) = change.planning(current) {
            match plan {
                PlanningEdit::Schedule(schedule) => fields.details.schedule = schedule,
                PlanningEdit::Priority(priority) => fields.details.priority = priority,
            }
            link
        } else if let Some((next, link)) = change
            .completion(current)
            .zip(change.completion_for.as_ref())
        {
            if !self.eligible_deletion(owner, id, link) {
                return Err(DomainError::business_rule(
                    "Only a linked leaf task can receive a Taskies completion.",
                    "PAIRED_COMPLETION_UNAVAILABLE",
                ));
            }
            status = next;
            link
        } else if let Some(link) = change.deletion(current) {
            if !self.eligible_deletion(owner, id, link) {
                return Err(DomainError::business_rule(
                    "Only a linked leaf task can be deleted by Taskies.",
                    "PAIRED_DELETE_UNAVAILABLE",
                ));
            }
            item.delete(edit)?;
            link
        } else {
            return Ok(false);
        };
        if !item.record().is_deleted() {
            item.update(edit, fields, status)?;
            self.taskies_detail(id, link)?.accepted = Some(edit.at);
        }
        validate_save(edit, item.record(), "work item")?;
        self.save_item(parent, edit, &item)?;
        Ok(true)
    }

    fn pair_label(
        &mut self,
        owner: Uuid,
        positions: &Positions<'_>,
        input: &PairedLabel,
    ) -> DomainResult<()> {
        let unavailable = || {
            DomainError::business_rule(
                "The reciprocal Taskies task or selected label changed.",
                "PAIRED_LABEL_UNAVAILABLE",
            )
        };
        if cursor(input.base)? == 0
            || cursor(input.task_base)? == 0
            || input.label_reference.app() != LinkApp::Taskies
            || input.label_reference.server() != input.task_reference.server()
            || positions.get(&("label", input.label)) != Some(&input.base)
            || positions.get(&("work", input.task)) != Some(&input.task_base)
            || !self.paired(input.task, &input.task_reference)
        {
            return Err(unavailable());
        }
        let (parent, edit_task) = self.task_edit(owner, input.task)?;
        let label = self
            .labels
            .get(input.label)
            .filter(|row| is_live(row.record(), owner))
            .ok_or_else(unavailable)?;
        label.scope().require_project(parent.project_id())?;
        let present = label.links().as_slice().contains(&input.label_reference);
        if let Some(project) = input.assign_project {
            if project != parent.project_id() || !input.linked || !present {
                return Err(unavailable());
            }
            let scope = WorkScope {
                parent,
                item_id: input.task,
            };
            if !self.assignments.values().any(|row| {
                is_live(row.record(), owner)
                    && row.label_id() == input.label
                    && row.scope() == scope
            }) {
                let record = Record::new(owner, None, edit_task.at)?;
                self.require_new_id(record.id())?;
                self.assignments.set(
                    record.id(),
                    LabelAssignment::new(record, scope, input.label),
                );
            }
        } else if input.linked != present {
            let edit = edit(label.record(), clock()?);
            let change = if input.linked {
                LinkChange::Add(input.label_reference.clone())
            } else {
                LinkChange::Remove(input.label_reference.clone())
            };
            self.labels
                .edit(input.label)
                .ok_or_else(unavailable)?
                .change_link(edit, change)?;
        }
        Ok(())
    }

    fn import_time(
        &mut self,
        owner: Uuid,
        positions: &Positions<'_>,
        input: &TimeImport,
    ) -> DomainResult<()> {
        let (_, edit) = self.task_edit(owner, input.task)?;
        let conflict = || {
            DomainError::business_rule(
                "A different or newer Taskies time snapshot is already saved.",
                "PAIRED_TIME_CONFLICT",
            )
        };
        if positions.get(&("work", input.task)) != Some(&input.base) {
            return Err(conflict());
        }
        if !self.paired(input.task, &input.reference) {
            return Err(DomainError::business_rule(
                "Both selected task links are required.",
                "PAIRED_TIME_UNAVAILABLE",
            ));
        }
        let entry = self.taskies_detail(input.task, &input.reference)?;
        if let Some(old) = &entry.time {
            if old.owner != input.source_owner || old.created != input.task_created_at {
                return Err(DomainError::business_rule(
                    "Use the original Taskies task and account, or unlink the task before replacing the source.",
                    "PAIRED_TIME_SOURCE_CHANGED",
                ));
            }
            if input.generation < old.generation
                || (input.generation == old.generation && input.entries != old.entries)
            {
                return Err(conflict());
            }
            if input.generation == old.generation {
                return Ok(());
            }
        }
        let changed = entry
            .time
            .as_ref()
            .map_or(!input.entries.is_empty(), |old| {
                old.entries != input.entries
            });
        entry.time = Some(ImportedTime {
            owner: input.source_owner,
            created: input.task_created_at,
            generation: input.generation,
            entries: input.entries.clone(),
        });
        if changed {
            self.revise_links(edit, Some(&input.reference))?;
        }
        Ok(())
    }
}
