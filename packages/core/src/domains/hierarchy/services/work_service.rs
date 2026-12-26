use std::sync::Arc;

use jiff::{Timestamp, civil::Date};
use uuid::{Uuid, Variant, Version};

use crate::domains::hierarchy::services::{input_text, instant};
use crate::shared::text::message;
use crate::{
    Activity, AppLinks, CommentScope, DomainError, DomainResult, Edit, Estimate, LinkChange,
    OpenTaskFilter, PaginatedResult, PaginationOptions, PlanningScope, Priority, Progress, Record,
    Schedule, TaskComment, TaskDetails, TaskFilter, TaskStatus, WorkFields, WorkHeader, WorkParent,
    WorkRepository, WorkScope,
};

/// Most people on one task or subtask.
pub const MAX_ASSIGNEES: usize = 10;

/// Omitted fields are retained. Some(None) clears an optional value.
#[derive(Default)]
pub struct WorkPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<Priority>,
    pub order: Option<u32>,
    pub estimate: Option<Option<Estimate>>,
    pub tracked_minutes: Option<Option<u32>>,
    pub start: Option<Option<Date>>,
    pub end: Option<Option<Date>>,
    pub status: Option<TaskStatus>,
}

impl WorkPatch {
    fn apply(self, edit: Edit, item: &mut WorkHeader) -> DomainResult<()> {
        item.record().checked(edit, false)?;
        let status = self.status.unwrap_or(item.status());
        let fields = self.merge(item.fields())?;
        item.update(edit, fields, status)
    }

    fn merge(self, current: &WorkFields) -> DomainResult<WorkFields> {
        input_text("description", self.description.as_deref())?;
        let details = &current.details;
        Ok(WorkFields {
            title: self.title.unwrap_or_else(|| current.title.clone()),
            order: self.order.unwrap_or(current.order),
            details: TaskDetails {
                description: self
                    .description
                    .unwrap_or_else(|| details.description.clone()),
                priority: self.priority.unwrap_or(details.priority),
                estimate: self.estimate.unwrap_or(details.estimate),
                tracked_minutes: self.tracked_minutes.unwrap_or(details.tracked_minutes),
                schedule: Schedule::new(
                    self.start.unwrap_or(details.schedule.start()),
                    self.end.unwrap_or(details.schedule.end()),
                )?,
            },
        })
    }
}

/// One patch for several tasks, with distinct preconditions in database lock order.
pub struct TaskBatch {
    owner: Uuid,
    edits: Vec<Edit>,
    status: Option<TaskStatus>,
    priority: Option<Priority>,
}

impl TaskBatch {
    pub fn new(
        owner: Uuid,
        actor: Uuid,
        at: Timestamp,
        mut targets: Vec<(Uuid, i64)>,
        status: Option<TaskStatus>,
        priority: Option<Priority>,
    ) -> DomainResult<Self> {
        if !(1..=50).contains(&targets.len()) {
            return Err(DomainError::validation("Select 1 to 50 tasks.").with_field("items"));
        }
        if status.is_none() && priority.is_none() {
            return Err(DomainError::validation("Provide a status or priority."));
        }
        targets.sort_unstable_by_key(|target| target.0);
        if targets.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(DomainError::validation("Select each task once.").with_field("items"));
        }
        let at = instant(at)?;
        let mut edits = Vec::with_capacity(targets.len());
        for (id, expected_revision) in targets {
            if id.get_variant() != Variant::RFC4122
                || id.get_version() != Some(Version::SortRand)
                || expected_revision < 1
            {
                return Err(DomainError::validation(
                    "Each task needs a UUIDv7 and positive revision.",
                )
                .with_field("items"));
            }
            edits.push(Edit {
                owner,
                actor,
                id,
                at,
                expected_revision,
            });
        }
        Ok(Self {
            owner,
            edits,
            status,
            priority,
        })
    }

    pub fn owner(&self) -> Uuid {
        self.owner
    }

    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    pub fn require_project(&self, project: Record, archived: bool) -> DomainResult<()> {
        project.require_live(self.owner)?;
        require_active(archived)
    }

    pub fn apply(&self, edit: Edit, item: &mut WorkHeader) -> DomainResult<()> {
        WorkPatch {
            status: self.status,
            priority: self.priority,
            ..Default::default()
        }
        .apply(edit, item)
    }
}

/// Tasks of an archived project cannot be changed together or moved.
pub fn require_active(archived: bool) -> DomainResult<()> {
    if archived {
        return Err(DomainError::business_rule(
            "Restore this project before editing tasks.",
            "PROJECT_ARCHIVED",
        ));
    }
    Ok(())
}

pub struct WorkService {
    work: Arc<dyn WorkRepository>,
}

impl WorkService {
    pub fn new(work: Arc<dyn WorkRepository>) -> Self {
        Self { work }
    }

    pub async fn create(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        client_id: Option<Uuid>,
        fields: WorkFields,
    ) -> DomainResult<WorkHeader> {
        self.create_with_status(parent, parent_edit, client_id, fields, TaskStatus::Todo)
            .await
    }

    pub async fn create_with_status(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        client_id: Option<Uuid>,
        fields: WorkFields,
        status: TaskStatus,
    ) -> DomainResult<WorkHeader> {
        let mut edit = normalized(parent_edit)?;
        // A restored history requires a subtask to start no earlier than its task.
        // The repository still checks the exact parent revision under its write lock.
        if let WorkParent::Task {
            project_id,
            task_id,
        } = parent
        {
            let task = self
                .get(edit.owner, WorkParent::Project(project_id), task_id)
                .await?;
            edit = edit.following(task.record());
        }
        let record = Record::new(edit.owner, client_id, edit.at)?;
        input_text("description", Some(&fields.details.description))?;
        let item = WorkHeader::restore(record, fields, status)?;
        self.work.create(parent, edit, &item).await?;
        Ok(item)
    }

    pub async fn get(&self, owner: Uuid, parent: WorkParent, id: Uuid) -> DomainResult<WorkHeader> {
        self.work
            .get(owner, parent, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Work item", id.to_string()))
    }

    pub async fn lookup(&self, owner: Uuid, id: Uuid) -> DomainResult<(WorkParent, WorkHeader)> {
        self.work
            .lookup(owner, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Work item", id.to_string()))
    }

    pub async fn links(&self, owner: Uuid, scope: WorkScope) -> DomainResult<(i64, AppLinks)> {
        self.work.links(owner, scope).await
    }

    pub async fn change_link(
        &self,
        parent: WorkParent,
        edit: Edit,
        change: LinkChange,
    ) -> DomainResult<i64> {
        self.work
            .change_link(parent, normalized(edit)?, change)
            .await
    }

    pub async fn activity(
        &self,
        owner: Uuid,
        scope: WorkScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.work.activity(owner, scope, page).await
    }

    pub async fn planning_tasks(
        &self,
        account: Uuid,
        projects: &[Uuid],
        goals: &[Uuid],
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>> {
        if !(1..=50).contains(&projects.len().saturating_add(goals.len())) {
            return Err(DomainError::validation("Select 1 to 50 projects or goals."));
        }
        self.work
            .planning_tasks(account, PlanningScope::Selected { projects, goals }, page)
            .await
    }

    /// Includes the projects others share with the account.
    pub async fn open_tasks(
        &self,
        account: Uuid,
        assigned: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>> {
        let scope = if assigned {
            PlanningScope::Assigned
        } else {
            PlanningScope::Open
        };
        self.work.planning_tasks(account, scope, page).await
    }

    pub async fn own_open_tasks(
        &self,
        owner: Uuid,
        projects: &[Uuid],
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>> {
        self.filtered_own_open_tasks(owner, projects, OpenTaskFilter::All, page)
            .await
    }

    pub async fn filtered_own_open_tasks(
        &self,
        owner: Uuid,
        projects: &[Uuid],
        filter: OpenTaskFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>> {
        self.work
            .planning_tasks(owner, PlanningScope::OwnOpen { projects, filter }, page)
            .await
    }

    pub async fn list(
        &self,
        owner: Uuid,
        parent: WorkParent,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>> {
        self.filtered(owner, parent, TaskFilter::default(), page)
            .await
    }

    pub async fn filtered(
        &self,
        owner: Uuid,
        parent: WorkParent,
        filter: TaskFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>> {
        self.work.list(owner, parent, filter, page).await
    }

    pub async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress> {
        self.work.progress(owner, parent).await
    }

    pub async fn update(
        &self,
        parent: WorkParent,
        edit: Edit,
        patch: WorkPatch,
    ) -> DomainResult<WorkHeader> {
        let edit = normalized(edit)?;
        let mut item = self.get(edit.owner, parent, edit.id).await?;
        let edit = edit.following(item.record());
        patch.apply(edit, &mut item)?;
        if item.record().revision() != edit.expected_revision {
            self.work.save(parent, edit, &item).await?;
        }
        Ok(item)
    }

    pub async fn patch_tasks(
        &self,
        project: Uuid,
        batch: TaskBatch,
    ) -> DomainResult<Vec<WorkHeader>> {
        self.work.patch_tasks(project, batch).await
    }

    /// Moves a task, with everything in it, to another project of the same owner.
    pub async fn relocate(
        &self,
        source: Uuid,
        target: Uuid,
        edit: Edit,
        confirm_sharing: bool,
    ) -> DomainResult<WorkHeader> {
        if source == target {
            return Err(
                DomainError::validation("The task is already in this project.")
                    .with_field("projectId"),
            );
        }
        self.work
            .relocate(source, target, normalized(edit)?, confirm_sharing)
            .await
    }

    pub async fn list_comments(
        &self,
        scope: CommentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<TaskComment>> {
        self.work.list_comments(scope, page).await
    }

    pub async fn post_comment(
        &self,
        scope: CommentScope,
        author: Uuid,
        body: String,
        at: Timestamp,
    ) -> DomainResult<TaskComment> {
        let body = message(&body)
            .filter(|body| !body.is_empty())
            .ok_or_else(|| {
                DomainError::validation("Enter a comment of 1–2,000 characters.").with_field("body")
            })?;
        let comment = TaskComment {
            id: crate::clock::identifier(),
            author,
            body,
            created_at: instant(at)?,
        };
        self.work.post_comment(scope, &comment).await?;
        Ok(comment)
    }

    pub async fn delete_comment(
        &self,
        scope: CommentScope,
        actor: Uuid,
        id: Uuid,
    ) -> DomainResult<()> {
        self.work.delete_comment(scope, actor, id).await
    }

    /// Replaces who works on a task or subtask.
    pub async fn assign(
        &self,
        parent: WorkParent,
        edit: Edit,
        mut assignees: Vec<Uuid>,
    ) -> DomainResult<WorkHeader> {
        assignees.sort_unstable();
        assignees.dedup();
        if assignees.len() > MAX_ASSIGNEES {
            return Err(
                DomainError::validation(format!("Assign at most {MAX_ASSIGNEES} people."))
                    .with_field("accountIds"),
            );
        }
        self.work
            .assign(parent, normalized(edit)?, &assignees)
            .await
    }

    pub async fn delete(&self, parent: WorkParent, edit: Edit) -> DomainResult<()> {
        self.delete_checked(parent, edit, None).await
    }

    pub async fn delete_checked(
        &self,
        parent: WorkParent,
        edit: Edit,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        let edit = normalized(edit)?;
        let mut item = self.get(edit.owner, parent, edit.id).await?;
        let edit = edit.following(item.record());
        item.delete(edit)?;
        self.work
            .save_checked(parent, edit, &item, unchanged_since)
            .await
    }
}

fn normalized(edit: Edit) -> DomainResult<Edit> {
    Ok(Edit {
        at: instant(edit.at)?,
        ..edit
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::civil::date;

    #[test]
    fn batches_require_distinct_versioned_tasks_and_changes() {
        let id = crate::clock::identifier();
        for targets in [
            vec![],
            vec![(id, 1), (id, 2)],
            vec![(id, 0)],
            vec![(Uuid::nil(), 1)],
            vec![(id, 1); 51],
        ] {
            assert!(
                TaskBatch::new(
                    id,
                    id,
                    Timestamp::UNIX_EPOCH,
                    targets,
                    Some(TaskStatus::Done),
                    None
                )
                .is_err()
            );
        }
        assert!(TaskBatch::new(id, id, Timestamp::UNIX_EPOCH, vec![(id, 1)], None, None).is_err());
    }

    #[test]
    fn patches_validate_retained_dates_and_distinguish_zero_from_unset() -> DomainResult<()> {
        let start = date(2028, 2, 29);
        let end = date(2028, 3, 1);
        let current = WorkFields {
            title: "Plant".into(),
            order: 7,
            details: TaskDetails {
                priority: Priority::High,
                estimate: Some(Estimate::new(2.5)?),
                tracked_minutes: Some(20),
                schedule: Schedule::new(Some(start), Some(end))?,
                ..Default::default()
            },
        };
        let invalid = WorkPatch {
            start: Some(Some(date(2028, 3, 2))),
            ..Default::default()
        };
        assert!(invalid.merge(&current).is_err());
        let patch = WorkPatch {
            start: Some(None),
            estimate: Some(None),
            tracked_minutes: Some(Some(0)),
            ..Default::default()
        };
        let merged = patch.merge(&current)?;
        assert_eq!(merged.title, current.title);
        assert_eq!(merged.order, current.order);
        assert_eq!(merged.details.priority, Priority::High);
        assert_eq!(merged.details.schedule, Schedule::new(None, Some(end))?);
        assert_eq!(merged.details.estimate, None);
        assert_eq!(merged.details.tracked_minutes, Some(0));
        Ok(())
    }
}
