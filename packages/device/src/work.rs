use std::collections::BTreeSet;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Activity, AppLinks, CommentScope, DomainError, DomainResult, Edit, LabelAssignment, LabelScope,
    LinkChange, OpenTaskFilter, PaginatedResult, PaginationOptions, PlanningScope, Progress,
    ProjectHeader, Record, TaskBatch, TaskComment, TaskFilter, TaskStatus, WorkHeader, WorkParent,
    WorkRepository, WorkScope, require_active, stale, validate_create, validate_save,
};
use milestones_core::{Role, Shared};
use uuid::Uuid;

use crate::rows::{Comment, Concerned, WorkRow};
use crate::spaces::Move;
use crate::store::{Data, Store, changed, follow, is_live, page, require_current};

fn missing(parent: WorkParent) -> DomainError {
    DomainError::not_found("Parent", parent.id().to_string())
}

fn not_found(id: Uuid) -> DomainError {
    DomainError::not_found("Work item", id.to_string())
}

fn kind(parent: WorkParent) -> &'static str {
    match parent {
        WorkParent::Project(_) => "task",
        WorkParent::Task { .. } => "subtask",
    }
}

fn description(item: &WorkHeader) -> &str {
    &item.fields().details.description
}

fn count<'a>(rows: impl Iterator<Item = &'a WorkRow>) -> Progress {
    let mut progress = Progress::default();
    for row in rows {
        progress.total += 1;
        progress.done += usize::from(row.item.status() == TaskStatus::Done);
    }
    progress
}

fn changes(old: &WorkHeader, new: &WorkHeader) -> Vec<&'static str> {
    let (before, after) = (&old.fields().details, &new.fields().details);
    changed([
        (old.fields().title != new.fields().title, "title"),
        (before.description != after.description, "description"),
        (old.status() != new.status(), "status"),
        (before.priority != after.priority, "priority"),
        (before.estimate != after.estimate, "estimate"),
        (
            before.tracked_minutes != after.tracked_minutes,
            "trackedMinutes",
        ),
        (old.fields().order != new.fields().order, "order"),
        (before.schedule.start() != after.schedule.start(), "start"),
        (before.schedule.end() != after.schedule.end(), "end"),
    ])
}

impl Data {
    pub(crate) fn create_work(
        &mut self,
        parent: WorkParent,
        parent_edit: Edit,
        item: &WorkHeader,
        links: Option<AppLinks>,
    ) -> DomainResult<()> {
        validate_create(parent_edit.owner, item.record(), "work item")?;
        if parent_edit.id != parent.id() {
            return Err(stale());
        }
        if item.record().created_at() != parent_edit.at {
            return Err(DomainError::validation(
                "New work must start at the parent edit time.",
            ));
        }
        if matches!(parent, WorkParent::Task { .. }) && item.status() != TaskStatus::Todo {
            return Err(DomainError::validation("New subtasks must start in Todo."));
        }
        parent.advance(*self.parent(parent_edit.owner, parent)?, parent_edit)?;
        self.require_new_id(item.id())?;
        self.work.set(item.id(), WorkRow::new(parent, item.clone()));
        let project = parent.project_id();
        let concerned = Concerned {
            mentioned: self.mentioned(parent_edit.owner, project, description(item), ""),
            ..Concerned::default()
        };
        let mut fields = vec![
            "title",
            "description",
            "status",
            "priority",
            "estimate",
            "trackedMinutes",
            "order",
            "start",
            "end",
        ];
        if let Some(links) = links {
            self.replace_links(item.id(), links);
            fields.push("links");
        }
        self.log_concerning(item.record(), parent_edit.actor, &fields, concerned);
        self.advance_parent(parent, parent_edit)
    }

    pub(crate) fn change_link(
        &mut self,
        parent: WorkParent,
        edit: Edit,
        change: LinkChange,
    ) -> DomainResult<i64> {
        self.parent(edit.owner, parent)?;
        let row = self
            .work_in(edit.owner, parent, edit.id)
            .ok_or_else(|| not_found(edit.id))?;
        let current = *row.record();
        let (record, links) = self.links_of(row.id()).apply(current, edit, change)?;
        if record.revision() == current.revision() {
            return Ok(record.revision());
        }
        if let Some(row) = self.work.edit(edit.id) {
            row.item = with_record(&row.item, record)?;
        }
        self.replace_links(edit.id, links);
        self.log(&record, edit.actor, &["links"]);
        Ok(record.revision())
    }

    pub fn links_of(&self, id: Uuid) -> AppLinks {
        self.work_links
            .get(id)
            .map(|row| row.links.clone())
            .unwrap_or_default()
    }

    /// The parent of new or changed work, or that it is missing.
    pub(crate) fn parent(&self, owner: Uuid, parent: WorkParent) -> DomainResult<&Record> {
        let project = self
            .live_project(owner, parent.project_id())
            .ok_or_else(|| missing(parent))?;
        match parent {
            WorkParent::Project(_) => Ok(project.record()),
            WorkParent::Task {
                project_id,
                task_id,
            } => self
                .work_in(owner, WorkParent::Project(project_id), task_id)
                .map(WorkRow::record)
                .ok_or_else(|| missing(parent)),
        }
    }

    /// Live siblings, in ID order.
    fn siblings(&self, owner: Uuid, parent: WorkParent) -> impl Iterator<Item = &WorkRow> {
        self.work
            .values()
            .filter(move |row| row.parent == parent && is_live(row.record(), owner))
    }

    fn work_in(&self, owner: Uuid, parent: WorkParent, id: Uuid) -> Option<&WorkRow> {
        self.work
            .get(id)
            .filter(|row| row.parent == parent && is_live(row.record(), owner))
    }

    /// Live work with a live path to its project.
    pub fn live_work(&self, owner: Uuid, scope: WorkScope) -> Option<&WorkRow> {
        self.parent(owner, scope.parent).ok()?;
        self.work_in(owner, scope.parent, scope.item_id)
    }

    /// Moves the parent of work that was added, removed or finished to its next revision.
    pub fn advance_parent(&mut self, parent: WorkParent, edit: Edit) -> DomainResult<()> {
        let record = parent.advance(*self.parent(edit.owner, parent)?, edit)?;
        let mut fields = vec!["progress"];
        match parent {
            WorkParent::Project(id) => {
                let progress = count(self.siblings(edit.owner, parent));
                let row = self.projects.edit(id).ok_or_else(|| missing(parent))?;
                let header = &row.header;
                let status = header.status().after_progress(progress);
                if status != header.status() {
                    fields.push("status");
                }
                row.header = ProjectHeader::restore(
                    record,
                    header.goal_id(),
                    header.fields().clone(),
                    status,
                )?;
            }
            WorkParent::Task { task_id, .. } => {
                let row = self.work.edit(task_id).ok_or_else(|| missing(parent))?;
                row.item = with_record(&row.item, record)?;
            }
        }
        self.log(&record, edit.actor, &fields);
        Ok(())
    }

    /// Replaces an item by its next revision, or deletes it with everything in it.
    fn write_item(
        &mut self,
        parent: WorkParent,
        edit: Edit,
        item: &WorkHeader,
    ) -> DomainResult<()> {
        let current = self
            .work_in(edit.owner, parent, edit.id)
            .ok_or_else(stale)?
            .item
            .clone();
        require_current(current.record(), edit, item.record())?;
        let record = item.record();
        if record.is_deleted() {
            let edit = self.after_work(edit, |row| row.parent.task_id() == Some(edit.id));
            let items = self.delete_work(edit, |row| {
                row.id() == edit.id || row.parent.task_id() == Some(edit.id)
            })?;
            return self.delete_links(edit, &items);
        }
        if let Some(row) = self.work.edit(edit.id) {
            row.item = item.clone().with_assignees(current.assignees().to_vec());
        }
        let concerned = Concerned {
            mentioned: self.mentioned(
                edit.owner,
                parent.project_id(),
                description(item),
                description(&current),
            ),
            ..Concerned::default()
        };
        self.log_concerning(record, edit.actor, &changes(&current, item), concerned);
        Ok(())
    }

    pub fn save_item(
        &mut self,
        parent: WorkParent,
        edit: Edit,
        item: &WorkHeader,
    ) -> DomainResult<()> {
        self.parent(edit.owner, parent)?;
        let previous = self
            .work_in(edit.owner, parent, edit.id)
            .ok_or_else(|| not_found(edit.id))?
            .item
            .status();
        self.write_item(parent, edit, item)?;
        if item.record().is_deleted() || previous.changes_progress(item.status()) {
            self.advance_parent(parent, edit)?;
        }
        Ok(())
    }

    pub(crate) fn active_project(&self, owner: Uuid, project: Uuid) -> DomainResult<()> {
        let row = self
            .live_project(owner, project)
            .ok_or_else(|| missing(WorkParent::Project(project)))?;
        require_active(row.header.fields().archived)
    }

    /// Labels of the first project cannot be on a task of another one.
    fn move_labels(
        &mut self,
        edit: Edit,
        source: Uuid,
        target: Uuid,
        moved: &BTreeSet<Uuid>,
    ) -> DomainResult<()> {
        let assignments: Vec<Uuid> = self
            .assignments
            .values()
            .filter(|row| moved.contains(&row.scope().item_id))
            .map(LabelAssignment::id)
            .collect();
        for id in assignments {
            let Some(mut row) = self.assignments.get(id).cloned() else {
                continue;
            };
            let stays = self
                .labels
                .get(row.label_id())
                .is_some_and(|label| label.scope() == LabelScope::Project(source));
            if stays && !row.record().is_deleted() {
                row.delete(follow(edit, row.record()))?;
            }
            let mut scope = row.scope();
            scope.parent = scope.parent.in_project(target);
            self.assignments.set(
                id,
                LabelAssignment::new(*row.record(), scope, row.label_id()),
            );
        }
        Ok(())
    }

    fn relocate(
        &mut self,
        source: Uuid,
        target: Uuid,
        edit: Edit,
        confirm_sharing: bool,
    ) -> DomainResult<WorkHeader> {
        let owner = edit.owner;
        self.active_project(owner, source)?;
        self.active_project(owner, target)?;
        let mut item = self
            .work_in(owner, WorkParent::Project(source), edit.id)
            .ok_or_else(|| DomainError::not_found("Task", edit.id.to_string()))?
            .item
            .clone();
        let edit = edit.following(item.record());
        item.relocate(edit)?;
        validate_save(edit, item.record(), "work item")?;
        if !confirm_sharing {
            self.confirm_audience(source, Shared::Project(target))?;
        }
        let moved: BTreeSet<Uuid> = self
            .work
            .values()
            .filter(|row| row.id() == edit.id || row.parent.task_id() == Some(edit.id))
            .map(WorkRow::id)
            .collect();
        self.move_labels(edit, source, target, &moved)?;
        for &id in &moved {
            let Some(row) = self.work.get(id) else {
                continue;
            };
            let staying: Vec<Uuid> = row
                .item
                .assignees()
                .iter()
                .copied()
                .filter(|account| self.is_in(*account, owner, Shared::Project(target)))
                .collect();
            let Some(row) = self.work.edit(id) else {
                continue;
            };
            row.parent = row.parent.in_project(target);
            row.values.clear();
            row.ranks.clear();
            if row.is_live() {
                let next = follow(edit, row.item.record());
                row.item.relocate(next).map_err(|_| stale())?;
                row.item = row.item.clone().with_assignees(staying);
                let record = *row.item.record();
                self.log(&record, edit.actor, &["projectId"]);
            }
        }
        self.advance_parent(WorkParent::Project(source), edit)?;
        self.advance_parent(WorkParent::Project(target), edit)?;
        self.work_in(owner, WorkParent::Project(target), edit.id)
            .map(|row| row.item.clone())
            .ok_or_else(|| not_found(edit.id))
    }

    /// Live tasks, and their live subtasks, with the project and the task they are in.
    fn planned(&self, owner: Uuid) -> impl Iterator<Item = (&WorkRow, &WorkRow)> {
        self.work.values().filter_map(move |row| {
            if !row.is_live() {
                return None;
            }
            self.role(owner, Shared::Project(row.parent.project_id()))?;
            let root = match row.parent.task_id() {
                None => row,
                Some(task) => self.work.get(task).filter(|task| task.is_live())?,
            };
            Some((row, root))
        })
    }

    /// Tasks the account works on, also through an open subtask.
    fn assigned(&self, account: Uuid) -> BTreeSet<Uuid> {
        self.work
            .values()
            .filter(|row| row.is_live() && row.item.assignees().contains(&account))
            .filter(|row| row.is_task() || row.item.status() != TaskStatus::Done)
            .map(|row| row.parent.task_id().unwrap_or(row.id()))
            .collect()
    }

    fn planning(&self, account: Uuid, scope: PlanningScope<'_>) -> Vec<&WorkRow> {
        let assigned = match scope {
            PlanningScope::Assigned => Some(self.assigned(account)),
            _ => None,
        };
        let approved = match scope {
            PlanningScope::OwnOpen { projects, filter } => {
                let projects = projects.iter().copied().collect::<BTreeSet<_>>();
                Some((projects, filter))
            }
            _ => None,
        };
        let mut rows: Vec<(&WorkRow, &WorkRow)> = self
            .planned(account)
            .filter(|(row, _)| {
                let project = row.parent.project_id();
                let Some(header) = self.projects.get(project).map(|row| &row.header) else {
                    return false;
                };
                if header.fields().archived {
                    return false;
                }
                if let Some((projects, _)) = &approved
                    && (header.record().owner() != account || !projects.contains(&project))
                {
                    return false;
                }
                let PlanningScope::Selected { projects, goals } = scope else {
                    return row.is_task()
                        && row.item.status() != TaskStatus::Done
                        && assigned.as_ref().is_none_or(|ids| ids.contains(&row.id()));
                };
                projects.contains(&project)
                    || header.goal_id().is_some_and(|goal| {
                        goals.contains(&goal) && self.role(account, Shared::Goal(goal)).is_some()
                    })
            })
            .collect();
        if let Some((projects, filter)) = approved {
            match filter {
                OpenTaskFilter::All => {}
                OpenTaskFilter::Due { from, before } => {
                    rows.retain(|(row, _)| {
                        row.item.fields().details.schedule.end().is_some_and(|due| {
                            from.is_none_or(|start| start <= due) && due < before
                        })
                    })
                }
                OpenTaskFilter::Blocked => {
                    let blocked = self.blocked_tasks(account, &projects);
                    rows.retain(|(row, _)| blocked.contains(&row.id()));
                }
            }
        }
        let order = |row: &WorkRow| row.item.fields().order;
        if matches!(scope, PlanningScope::Selected { .. }) {
            rows.sort_by_key(|(row, root)| {
                (
                    row.parent.project_id(),
                    order(root),
                    root.id(),
                    !row.is_task(),
                    order(row),
                    row.id(),
                )
            });
        } else {
            rows.sort_by_key(|(row, _)| {
                let due = row.item.fields().details.schedule.end();
                (
                    due.is_none(),
                    due,
                    row.parent.project_id(),
                    order(row),
                    row.id(),
                )
            });
        }
        rows.into_iter().map(|(row, _)| row).collect()
    }

    fn commented_task(&self, scope: CommentScope, archived: bool) -> DomainResult<()> {
        self.live_project(scope.owner, scope.project)
            .filter(|row| archived || !row.header.fields().archived)
            .and_then(|_| self.work_in(scope.owner, WorkParent::Project(scope.project), scope.task))
            .map(|_| ())
            .ok_or_else(|| DomainError::not_found("Task", scope.task.to_string()))
    }
}

/// The same item with another revision.
pub(crate) fn with_record(item: &WorkHeader, record: Record) -> DomainResult<WorkHeader> {
    Ok(
        WorkHeader::restore(record, item.fields().clone(), item.status())?
            .with_assignees(item.assignees().to_vec()),
    )
}

fn planned(row: &WorkRow) -> (WorkParent, WorkHeader) {
    (row.parent, row.item.clone())
}

#[async_trait]
impl WorkRepository for Store {
    async fn create(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        item: &WorkHeader,
    ) -> DomainResult<()> {
        self.write(|data| data.create_work(parent, parent_edit, item, None))
    }

    async fn get(
        &self,
        owner: Uuid,
        parent: WorkParent,
        id: Uuid,
    ) -> DomainResult<Option<WorkHeader>> {
        let scope = WorkScope {
            parent,
            item_id: id,
        };
        Ok(self.read(|data| data.live_work(owner, scope).map(|row| row.item.clone())))
    }

    async fn lookup(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<(WorkParent, WorkHeader)>> {
        Ok(self.read(|data| {
            let parent = data.work.get(id)?.parent;
            let scope = WorkScope {
                parent,
                item_id: id,
            };
            data.live_work(owner, scope).map(planned)
        }))
    }

    async fn links(&self, owner: Uuid, scope: WorkScope) -> DomainResult<(i64, AppLinks)> {
        self.read(|data| {
            data.live_work(owner, scope)
                .map(|row| (row.record().revision(), data.links_of(row.id())))
                .ok_or_else(|| not_found(scope.item_id))
        })
    }

    async fn change_link(
        &self,
        parent: WorkParent,
        edit: Edit,
        change: LinkChange,
    ) -> DomainResult<i64> {
        self.write(|data| data.change_link(parent, edit, change))
    }

    async fn activity(
        &self,
        owner: Uuid,
        scope: WorkScope,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.read(|data| {
            let record = data
                .work
                .get(scope.item_id)
                .filter(|row| row.parent == scope.parent)
                .map(WorkRow::record);
            data.history(record, owner, kind(scope.parent), scope.item_id, options)
        })
    }

    async fn list(
        &self,
        owner: Uuid,
        parent: WorkParent,
        filter: TaskFilter,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>> {
        self.read(|data| {
            data.parent(owner, parent)?;
            data.require_filter_fields(parent.project_id(), &filter)?;
            let matcher = data.matcher(owner, parent.project_id(), &filter);
            let mut rows: Vec<&WorkRow> = data
                .siblings(owner, parent)
                .filter(|row| matcher.matches(row))
                .collect();
            rows.sort_by_key(|row| (row.item.fields().order, row.id()));
            Ok(page(rows, options, |row| row.item.clone()))
        })
    }

    async fn planning_tasks(
        &self,
        account: Uuid,
        scope: PlanningScope<'_>,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>> {
        Ok(self.read(|data| page(data.planning(account, scope), options, planned)))
    }

    async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress> {
        self.read(|data| {
            data.parent(owner, parent)?;
            Ok(count(data.siblings(owner, parent)))
        })
    }

    async fn patch_tasks(&self, project: Uuid, batch: TaskBatch) -> DomainResult<Vec<WorkHeader>> {
        let parent = WorkParent::Project(project);
        let owner = batch.owner();
        self.write(|data| {
            let row = data
                .live_project(owner, project)
                .ok_or_else(|| missing(parent))?;
            batch.require_project(*row.record(), row.header.fields().archived)?;
            let mut items = Vec::with_capacity(batch.edits().len());
            for edit in batch.edits() {
                let row = data
                    .work_in(owner, parent, edit.id)
                    .ok_or_else(|| DomainError::not_found("Task", "selection"))?;
                items.push(row.item.clone());
            }
            let mut progress = None;
            for (&edit, item) in batch.edits().iter().zip(&mut items) {
                let edit = edit.following(item.record());
                let previous = item.status();
                batch.apply(edit, item)?;
                if item.record().revision() != edit.expected_revision {
                    validate_save(edit, item.record(), "work item")?;
                    data.write_item(parent, edit, item)?;
                    if previous.changes_progress(item.status()) {
                        progress = Some(edit);
                    }
                }
            }
            if let Some(edit) = progress {
                data.advance_parent(parent, edit)?;
            }
            Ok(items)
        })
    }

    async fn save_checked(
        &self,
        parent: WorkParent,
        edit: Edit,
        item: &WorkHeader,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        validate_save(edit, item.record(), "work item")?;
        self.write(|data| {
            if let Some(since) = unchanged_since {
                let kind = match parent {
                    WorkParent::Project(_) => "task",
                    WorkParent::Task { .. } => "subtask",
                };
                data.check_creation(edit, kind, since)?;
            }
            data.save_item(parent, edit, item)
        })
    }

    async fn relocate(
        &self,
        source: Uuid,
        target: Uuid,
        edit: Edit,
        confirm_sharing: bool,
    ) -> DomainResult<WorkHeader> {
        self.write(|data| {
            let item = data.relocate(source, target, edit, confirm_sharing)?;
            data.moves.push(Move {
                project: target,
                task: true,
                confirmed: confirm_sharing,
            });
            Ok(item)
        })
    }

    async fn list_comments(
        &self,
        scope: CommentScope,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<TaskComment>> {
        self.read(|data| {
            data.commented_task(scope, true)?;
            let mut comments: Vec<&Comment> = data
                .comments
                .values()
                .filter(|comment| comment.task == scope.task)
                .collect();
            comments.sort_by_key(|comment| std::cmp::Reverse((comment.created_at, comment.id)));
            Ok(page(comments, options, |comment| TaskComment {
                id: comment.id,
                author: comment.author,
                body: comment.body.clone(),
                created_at: comment.created_at,
            }))
        })
    }

    async fn post_comment(&self, scope: CommentScope, comment: &TaskComment) -> DomainResult<()> {
        self.write(|data| {
            let project = WorkParent::Project(scope.project);
            data.parent(scope.owner, project)?;
            data.commented_task(scope, false)?;
            let assigned = data.work.get(scope.task);
            let concerned = Concerned {
                assigned: assigned.map_or_else(Vec::new, |row| row.item.assignees().to_vec()),
                mentioned: data.mentioned(scope.owner, scope.project, &comment.body, ""),
            };
            data.comments.set(
                comment.id,
                Comment {
                    id: comment.id,
                    task: scope.task,
                    author: comment.author,
                    body: comment.body.clone(),
                    created_at: comment.created_at,
                    concerned,
                },
            );
            Ok(())
        })
    }

    async fn delete_comment(&self, scope: CommentScope, actor: Uuid, id: Uuid) -> DomainResult<()> {
        self.write(|data| {
            data.commented_task(scope, false)?;
            if data.role(actor, Shared::Project(scope.project)) < Some(Role::Editor) {
                return Err(DomainError::forbidden("You can’t edit this project."));
            }
            let comment = data
                .comments
                .get(id)
                .filter(|row| row.task == scope.task && row.id == id)
                .ok_or_else(|| DomainError::not_found("Comment", id.to_string()))?;
            scope.require_removal(actor, comment.author)?;
            data.comments.remove(id);
            Ok(())
        })
    }

    async fn assign(
        &self,
        parent: WorkParent,
        edit: Edit,
        assignees: &[Uuid],
    ) -> DomainResult<WorkHeader> {
        self.write(|data| {
            data.parent(edit.owner, parent)?;
            let mut item = data
                .work_in(edit.owner, parent, edit.id)
                .ok_or_else(|| not_found(edit.id))?
                .item
                .clone();
            let before = item.assignees().to_vec();
            let project = Shared::Project(parent.project_id());
            let outside = |account: &Uuid| !data.is_in(*account, edit.owner, project);
            if assignees.iter().any(outside) {
                return Err(
                    DomainError::validation("Assign only people in the project.")
                        .with_field("accountIds"),
                );
            }
            let edit = edit.following(item.record());
            item.assign(edit, assignees.to_vec())?;
            if item.record().revision() == edit.expected_revision {
                return Ok(item);
            }
            validate_save(edit, item.record(), "work item")?;
            let mut assigned = item.assignees().to_vec();
            assigned.retain(|account| !before.contains(account));
            let concerned = Concerned {
                assigned,
                ..Concerned::default()
            };
            data.log_concerning(item.record(), edit.actor, &["assignees"], concerned);
            if let Some(row) = data.work.edit(edit.id) {
                row.item = item.clone();
            }
            Ok(item)
        })
    }
}
