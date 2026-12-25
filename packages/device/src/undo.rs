use std::collections::BTreeSet;

use jiff::Timestamp;
use milestones_core::domains::mcp::guard_creation_undo;
use milestones_core::{AttachmentTarget, DependencyId, DomainResult, Edit, LabelScope, Shared};

use crate::store::{Data, is_live};

impl Data {
    pub fn check_creation(&self, edit: Edit, kind: &str, since: Timestamp) -> DomainResult<()> {
        let mut blockers = Vec::new();
        let project = kind == "project";
        let target = match kind {
            "goal" => Some(Shared::Goal(edit.id)),
            "project" => Some(Shared::Project(edit.id)),
            _ => None,
        };
        if let Some(target) = target {
            if self.updates.values().any(|update| update.target == target) {
                blockers.push("status updates");
            }
            let people = self.people_in(target);
            if people
                .iter()
                .any(|person| !person.inherited && person.invited_as.is_none())
            {
                blockers.push("members");
            }
            if people
                .iter()
                .any(|person| !person.inherited && person.invited_as.is_some())
            {
                blockers.push("invitations");
            }
        }
        if kind == "goal"
            && self.projects.values().any(|row| {
                is_live(row.record(), edit.owner) && row.header.goal_id() == Some(edit.id)
            })
        {
            blockers.push("linked projects");
        }
        let work: BTreeSet<_> = self
            .work
            .values()
            .filter(|row| {
                is_live(row.record(), edit.owner)
                    && if project {
                        row.parent.project_id() == edit.id
                    } else {
                        row.id() == edit.id || row.parent.task_id() == Some(edit.id)
                    }
            })
            .map(|row| row.id())
            .collect();
        if self.attachments.values().any(|row| {
            is_live(row.item.record(), edit.owner)
                && match row.item.target() {
                    AttachmentTarget::Goal(goal) => goal == edit.id,
                    AttachmentTarget::Task(task) | AttachmentTarget::Subtask(task) => {
                        work.contains(&task)
                    }
                }
        }) {
            blockers.push("files");
        }
        if self
            .comments
            .values()
            .any(|comment| work.contains(&comment.task))
        {
            blockers.push("comments");
        }
        if self.assignments.values().any(|assignment| {
            is_live(assignment.record(), edit.owner)
                && assignment.record().updated_at() > since
                && work.contains(&assignment.scope().item_id)
        }) {
            blockers.push("label assignments");
        }
        if project
            && work
                .iter()
                .filter_map(|&id| self.work.get(id))
                .any(|row| row.record().updated_at() > since)
        {
            blockers.push("tasks or subtasks");
        }
        if kind == "task" && work.iter().any(|&id| id != edit.id) {
            blockers.push("subtasks");
        }
        if project {
            self.check_project_creation(edit, since, &mut blockers);
        }
        if self.dependencies.values().any(|edge| {
            is_live(edge.record(), edit.owner)
                && edge.record().updated_at() > since
                && [edge.blocker(), edge.blocked()]
                    .into_iter()
                    .any(|endpoint| {
                        let id = match endpoint {
                            DependencyId::Project(id)
                            | DependencyId::Task(id)
                            | DependencyId::Subtask(id) => id,
                        };
                        id == edit.id || work.contains(&id)
                    })
        }) {
            blockers.push("dependencies");
        }
        guard_creation_undo(&blockers)
    }

    fn check_project_creation(
        &self,
        edit: Edit,
        since: Timestamp,
        blockers: &mut Vec<&'static str>,
    ) {
        let changed = |record: &milestones_core::Record| {
            is_live(record, edit.owner) && record.updated_at() > since
        };
        if self
            .views
            .values()
            .any(|row| row.view.project_id() == edit.id && changed(row.view.record()))
        {
            blockers.push("views");
        }
        if self
            .fields
            .values()
            .any(|row| row.field.project_id() == edit.id && changed(row.field.record()))
        {
            blockers.push("custom fields");
        }
        if self
            .labels
            .values()
            .any(|label| label.scope() == LabelScope::Project(edit.id) && changed(label.record()))
        {
            blockers.push("labels");
        }
    }
}
