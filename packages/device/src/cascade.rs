//! What goes away with a deleted record.

use std::collections::BTreeSet;

use milestones_core::{AttachmentTarget, DependencyId, DomainResult, Edit, LabelScope};
use uuid::Uuid;

use crate::rows::WorkRow;
use crate::store::{Data, follow};

fn target_id(target: AttachmentTarget) -> Uuid {
    match target {
        AttachmentTarget::Goal(id) | AttachmentTarget::Task(id) | AttachmentTarget::Subtask(id) => {
            id
        }
    }
}

fn endpoint_id(endpoint: DependencyId) -> Uuid {
    match endpoint {
        DependencyId::Project(id) | DependencyId::Task(id) | DependencyId::Subtask(id) => id,
    }
}

// Every table has rows with `record()` and `delete()`. Collect first: editing borrows the table.
macro_rules! delete_rows {
    ($table:expr, $edit:expr, |$row:ident| $select:expr) => {{
        let ids: Vec<Uuid> = $table
            .iter()
            .filter(|(_, $row)| {
                $row.record().owner() == $edit.owner && !$row.record().is_deleted() && $select
            })
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            if let Some(row) = $table.edit(id) {
                let edit = follow($edit, row.record());
                row.delete(edit)?;
            }
        }
    }};
}

impl Data {
    /// Parents must outlive children in a backup, including previously deleted ones.
    pub fn after_work(&self, edit: Edit, select: impl Fn(&WorkRow) -> bool) -> Edit {
        self.work
            .values()
            .filter(|row| row.record().owner() == edit.owner && select(row))
            .fold(edit, |next, row| next.following(row.record()))
    }

    /// The attachments, label assignments and dependencies of deleted records.
    pub fn delete_links(&mut self, edit: Edit, items: &BTreeSet<Uuid>) -> DomainResult<()> {
        delete_rows!(self.attachments, edit, |row| items
            .contains(&target_id(row.item.target())));
        delete_rows!(self.assignments, edit, |row| items
            .contains(&row.scope().item_id));
        delete_rows!(self.dependencies, edit, |row| items
            .contains(&endpoint_id(row.blocker()))
            || items.contains(&endpoint_id(row.blocked())));
        Ok(())
    }

    pub fn delete_assignments_of(&mut self, edit: Edit, label: Uuid) -> DomainResult<()> {
        delete_rows!(self.assignments, edit, |row| row.label_id() == label);
        Ok(())
    }

    /// Tasks and subtasks, with their history. Returns every work item that was selected.
    pub fn delete_work(
        &mut self,
        edit: Edit,
        select: impl Fn(&WorkRow) -> bool,
    ) -> DomainResult<BTreeSet<Uuid>> {
        let selected: Vec<(Uuid, bool)> = self
            .work
            .values()
            .filter(|row| row.record().owner() == edit.owner && select(row))
            .map(|row| (row.id(), row.is_live()))
            .collect();
        for &(id, live) in &selected {
            let Some(row) = live.then(|| self.work.edit(id)).flatten() else {
                continue;
            };
            let edit = follow(edit, row.item.record());
            row.item.delete(edit)?;
            row.ranks.clear();
            let record = *row.item.record();
            self.log_deleted(&record, edit.actor);
        }
        let items: BTreeSet<_> = selected.into_iter().map(|(id, _)| id).collect();
        if edit.actor != edit.owner {
            // An editor has no access to the owner's private space. Send removals for the
            // comments as well, before their parent disappears on the owner's device.
            let comments: Vec<_> = self
                .comments
                .iter()
                .filter(|(_, comment)| items.contains(&comment.task))
                .map(|(id, _)| id)
                .collect();
            for id in comments {
                self.comments.remove(id);
            }
        }
        Ok(items)
    }

    /// Everything inside a project.
    pub fn delete_project_content(&mut self, edit: Edit) -> DomainResult<()> {
        let project = edit.id;
        let mut items = self.delete_work(edit, |row| row.parent.project_id() == project)?;
        delete_rows!(self.views, edit, |row| row.view.project_id() == project);
        delete_rows!(self.fields, edit, |row| row.field.project_id() == project);
        items.insert(project);
        self.delete_links(edit, &items)?;
        delete_rows!(self.labels, edit, |row| row.scope()
            == LabelScope::Project(project));
        Ok(())
    }
}
