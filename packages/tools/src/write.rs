use std::collections::BTreeMap;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use jiff::Timestamp;
use milestones_core::{
    AppLink, Attachment, AttachmentService, BackupProjects, CommentScope, DependencyScope,
    DomainError, Estimate, FieldType, FieldValue, GoalPatch, LabelFields, LabelScope, LinkChange,
    NewView, PaginationOptions, Presentation, ProjectCopy, ProjectFields, ProjectPatch, Schedule,
    TaskBatch, TaskDetails, TaskStatus, ViewChange, WorkFields, WorkParent, WorkPatch, WorkScope,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::args::{self, FieldInput, Item};
use crate::read::{TASK_LABELS, parent, unavailable};
use crate::{
    Answer, CallError, CallResult, ChangeResult, FileContent, Files, NewFile, Step, Toolbox,
    Undone, id, record,
};

const MAX_FILE_BYTES: u64 = 1024 * 1024;

fn large() -> CallError {
    CallError::Arguments("a file can have up to 1 MiB here".into())
}

fn deleted(id: Uuid) -> Value {
    json!({"id": id, "deleted": true})
}

fn field_value(kind: FieldType, input: FieldInput) -> Result<FieldValue, CallError> {
    let mismatch = || CallError::Arguments("the value does not fit the type of the field".into());
    Ok(match (kind, input) {
        (FieldType::Text, FieldInput::Text(text)) => FieldValue::Text(text),
        (FieldType::Number, FieldInput::Number(number)) => FieldValue::Number(number),
        (FieldType::Date, FieldInput::Text(text)) => {
            FieldValue::Date(text.parse().map_err(|_| mismatch())?)
        }
        (FieldType::SingleSelect, FieldInput::Text(text)) => {
            FieldValue::SingleSelect(text.parse().map_err(|_| mismatch())?)
        }
        (FieldType::Iteration, FieldInput::Text(text)) => {
            FieldValue::Iteration(text.parse().map_err(|_| mismatch())?)
        }
        _ => return Err(mismatch()),
    })
}

const PROJECT: [&str; 8] = [
    "goalId",
    "title",
    "description",
    "readme",
    "start",
    "end",
    "archived",
    "status",
];

const TASK: [&str; 9] = [
    "order",
    "title",
    "description",
    "priority",
    "estimate",
    "trackedMinutes",
    "start",
    "end",
    "status",
];

fn restored(tool: &str, key: &str, before: &Value, after: Value, keys: &[&str]) -> Answer {
    let mut arguments = json!({});
    arguments[key] = after["id"].clone();
    let undo = Step::restore(tool, arguments, before, &after, keys);
    Answer::undone_by(after, undo)
}

/// The media type from a client is only a label. The bytes decide what the file is shown as.
fn image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

impl Toolbox<'_> {
    pub(crate) async fn create_goal(&self, input: args::CreateGoal) -> ChangeResult {
        self.every_project()?;
        let presentation = Presentation {
            description: input.description.unwrap_or_default(),
            ..Default::default()
        };
        let goals = &self.services.goals;
        let goal = goals
            .create(self.owner, None, self.now, &input.title, presentation, 0)
            .await?;
        Ok(Answer::created(
            record::goal_details(&goal),
            "delete_goal",
            "goalId",
        ))
    }

    pub(crate) async fn update_goal(&self, input: args::UpdateGoal) -> ChangeResult {
        self.every_project()?;
        let patch = GoalPatch {
            order: input.order,
            title: input.title,
            description: input.description,
            ..Default::default()
        };
        let before = self.services.goals.get(self.owner, input.goal_id).await?;
        let edit = self.edit(input.goal_id, input.revision);
        let goal = self.services.goals.update(edit, patch).await?;
        Ok(restored(
            "update_goal",
            "goalId",
            &record::goal_details(&before),
            record::goal_details(&goal),
            &["order", "title", "description"],
        ))
    }

    pub(crate) async fn create_project(&self, input: args::CreateProject) -> ChangeResult {
        self.every_project()?;
        let fields = ProjectFields {
            title: input.title,
            presentation: Presentation {
                description: input.description.unwrap_or_default(),
                ..Default::default()
            },
            readme: input.readme.unwrap_or_default(),
            schedule: Schedule::new(input.start, input.end)?,
            ..Default::default()
        };
        let projects = &self.services.projects;
        let project = projects
            .create(self.owner, None, self.now, input.goal_id, fields)
            .await?;
        Ok(Answer::created(
            record::project_details(&project),
            "delete_project",
            "projectId",
        ))
    }

    pub(crate) async fn copy_project(&self, input: args::CopyProject) -> ChangeResult {
        self.every_project()?;
        self.reach(input.project_id)?;
        let copy = ProjectCopy {
            source: input.project_id,
            title: input.title,
            goal_id: input.goal_id,
            schedule: Schedule::new(input.start, input.end)?,
            tasks: input.include_tasks.unwrap_or(false),
        };
        let project = self.services.projects.copy(self.owner, copy).await?;
        Ok(Answer::created(
            record::project_details(&project),
            "delete_project",
            "projectId",
        ))
    }

    pub(crate) async fn update_project(&self, input: args::UpdateProject) -> ChangeResult {
        self.reach(input.project_id)?;
        if input.goal_id.is_some() {
            self.every_project()?;
        }
        let patch = ProjectPatch {
            confirm_sharing: input.confirm_sharing.unwrap_or_default(),
            goal_id: input.goal_id,
            title: input.title,
            description: input.description,
            readme: input.readme,
            start: input.start,
            end: input.end,
            archived: input.archived,
            status: input.status.map(Into::into),
            ..Default::default()
        };
        let before = self
            .services
            .projects
            .get(self.owner, input.project_id)
            .await?;
        let edit = self.edit(input.project_id, input.revision);
        let project = self.services.projects.update(edit, patch).await?;
        Ok(restored(
            "update_project",
            "projectId",
            &record::project_details(&before),
            record::project_details(&project),
            &PROJECT,
        ))
    }

    pub(crate) async fn create_task(&self, input: args::CreateTask) -> ChangeResult {
        self.reach(input.project_id)?;
        let parent = parent(input.project_id, input.parent_task_id);
        let container = match input.parent_task_id {
            None => {
                let projects = &self.services.projects;
                *projects.get(self.owner, input.project_id).await?.record()
            }
            Some(id) => {
                let (scope, task) = self.task(id).await?;
                if scope.parent.id() != input.project_id {
                    return Err(CallError::Arguments(
                        "parentTaskId must name a top-level task of the project".into(),
                    ));
                }
                *task.record()
            }
        };
        let fields = WorkFields {
            title: input.title,
            details: TaskDetails {
                description: input.description.unwrap_or_default(),
                priority: input.priority.map(Into::into).unwrap_or_default(),
                schedule: Schedule::new(input.start, input.end)?,
                estimate: input.estimate.map(Estimate::new).transpose()?,
                tracked_minutes: None,
            },
            order: 0,
        };
        let status = input.status.map_or(TaskStatus::Todo, Into::into);
        let edit = self.edit(container.id(), container.revision());
        let work = &self.services.work;
        let task = work
            .create_with_status(parent, edit, None, fields, status)
            .await?;
        Ok(Answer::created(
            record::task_details(parent, &task),
            "delete_task",
            "taskId",
        ))
    }

    pub(crate) async fn update_task(&self, input: args::UpdateTask) -> ChangeResult {
        let (scope, before) = self.task(input.task_id).await?;
        let estimate = match input.estimate {
            Some(points) => Some(points.map(Estimate::new).transpose()?),
            None => None,
        };
        let patch = WorkPatch {
            order: input.order,
            title: input.title,
            description: input.description,
            priority: input.priority.map(Into::into),
            estimate,
            tracked_minutes: input.tracked_minutes,
            start: input.start,
            end: input.end,
            status: input.status.map(Into::into),
        };
        let edit = self.edit(input.task_id, input.revision);
        let task = self.services.work.update(scope.parent, edit, patch).await?;
        Ok(restored(
            "update_task",
            "taskId",
            &record::task_details(scope.parent, &before),
            record::task_details(scope.parent, &task),
            &TASK,
        ))
    }

    pub(crate) async fn move_task(&self, input: args::MoveTask) -> ChangeResult {
        let (scope, _) = self.task(input.task_id).await?;
        self.reach(input.project_id)?;
        let WorkParent::Project(source) = scope.parent else {
            return Err(CallError::Arguments(
                "a subtask moves with its task, so name the task".into(),
            ));
        };
        let edit = self.edit(input.task_id, input.revision);
        let work = &self.services.work;
        let task = work
            .relocate(
                source,
                input.project_id,
                edit,
                input.confirm_sharing.unwrap_or_default(),
            )
            .await?;
        let undo = json!({
            "taskId": task.id(), "revision": task.record().revision(), "projectId": source,
        });
        let target = WorkParent::Project(input.project_id);
        Ok(Answer::undone_by(
            record::task_details(target, &task),
            [Step::new("move_task", undo)],
        ))
    }

    pub(crate) async fn add_comment(&self, input: args::AddComment) -> CallResult {
        let scope = self.comments(input.task_id).await?;
        let work = &self.services.work;
        let names = self.services.people.names(&[self.owner]).await?;
        let comment = work
            .post_comment(scope, self.owner, input.body, self.now)
            .await?;
        Ok(record::comment(
            &comment,
            names.get(&self.owner).map(String::as_str),
            self.owner,
        ))
    }

    pub(crate) async fn set_field_value(&self, input: args::SetFieldValue) -> ChangeResult {
        let (scope, _) = self.task(input.task_id).await?;
        let project = scope.parent.project_id();
        let fields = &self.services.fields;
        let field = fields.get(self.owner, project, input.field_id).await?;
        let value = input
            .value
            .map(|value| field_value(field.field_type(), value))
            .transpose()?;
        let (_, before) = fields
            .value(self.owner, project, input.task_id, field.id())
            .await?;
        let revision = fields
            .set_value(
                project,
                field.id(),
                field.record().revision(),
                self.edit(input.task_id, input.revision),
                value.as_ref(),
            )
            .await?;
        let undo = (before != value).then(|| {
            let before = before.as_ref().map(record::field_value);
            Step::new("set_field_value", json!({
                "taskId": input.task_id, "fieldId": field.id(), "revision": revision, "value": before,
            }))
        });
        let value = value.as_ref().map(record::field_value);
        Ok(Answer::undone_by(
            json!({"value": value, "taskRevision": revision}),
            undo,
        ))
    }

    pub(crate) async fn create_label(&self, input: args::CreateLabel) -> ChangeResult {
        let scope = match input.project_id {
            Some(project) => {
                self.reach(project)?;
                LabelScope::Project(project)
            }
            None => {
                self.every_project()?;
                LabelScope::Shared
            }
        };
        let fields = LabelFields {
            name: input.name,
            color: input.color,
            description: input.description.unwrap_or_default(),
        };
        let labels = &self.services.labels;
        let label = labels
            .create(self.owner, scope, None, self.now, fields)
            .await?;
        Ok(Answer::created(
            record::label(&label),
            "delete_label",
            "labelId",
        ))
    }

    pub(crate) async fn assign_label(&self, input: args::AssignLabel) -> ChangeResult {
        let (scope, _) = self.task(input.task_id).await?;
        let labels = &self.services.labels;
        let assignment = labels
            .assign(self.owner, scope, input.label_id, None, self.now)
            .await?;
        let undo = json!({
            "taskId": input.task_id, "assignmentId": assignment.id(),
            "revision": assignment.record().revision(),
        });
        Ok(Answer::undone_by(
            record::assignment(&assignment),
            [Step::new("unassign_label", undo)],
        ))
    }

    pub(crate) async fn unassign_label(&self, input: args::UnassignLabel) -> ChangeResult {
        let (scope, _) = self.task(input.task_id).await?;
        let assigned = self
            .services
            .labels
            .assignments(self.owner, scope, TASK_LABELS)
            .await?;
        let mut assigned = assigned.items.iter();
        let label = assigned
            .find(|row| row.id() == input.assignment_id)
            .map(|row| row.label_id());
        let edit = self.edit(input.assignment_id, input.revision);
        self.services.labels.unassign(scope, edit).await?;
        let undo = label.map(|label| {
            Step::new(
                "assign_label",
                json!({"taskId": input.task_id, "labelId": label}),
            )
        });
        Ok(Answer::undone_by(deleted(input.assignment_id), undo))
    }

    pub(crate) async fn add_dependency(&self, input: args::AddDependency) -> ChangeResult {
        let (blocker, blocked) =
            tokio::try_join!(self.item(input.blocker), self.item(input.blocked))?;
        let dependencies = &self.services.dependencies;
        let dependency = dependencies
            .create(self.owner, blocker, blocked, None, self.now)
            .await?;
        Ok(Answer::created(
            record::dependency(&dependency),
            "remove_dependency",
            "dependencyId",
        ))
    }

    async fn item(&self, item: Item) -> Result<DependencyScope, CallError> {
        match item {
            Item::ProjectId(id) => {
                self.reach(id)?;
                Ok(DependencyScope::Project(id))
            }
            Item::TaskId(id) => Ok(DependencyScope::Work(self.task(id).await?.0)),
        }
    }

    pub(crate) async fn remove_dependency(&self, input: args::DependencyRef) -> ChangeResult {
        let id = input.dependency_id;
        let dependencies = &self.services.dependencies;
        let dependency = dependencies.get(self.owner, id).await?;
        if !self.reaches_item(dependency.blocker()).await?
            || !self.reaches_item(dependency.blocked()).await?
        {
            return Err(CallError::OutOfReach);
        }
        dependencies.delete(self.edit(id, input.revision)).await?;
        let undo = json!({
            "blocker": record::item(dependency.blocker()),
            "blocked": record::item(dependency.blocked()),
        });
        Ok(Answer::undone_by(
            deleted(id),
            [Step::new("add_dependency", undo)],
        ))
    }

    pub(crate) async fn create_view(&self, input: args::CreateView) -> ChangeResult {
        self.reach(input.project_id)?;
        let projects = &self.services.projects;
        let project = projects.get(self.owner, input.project_id).await?;
        let new = NewView {
            title: input.title,
            layout: input.layout.into(),
            filter: input.filter.unwrap_or_default(),
            sort: Default::default(),
            order: None,
        };
        let edit = self.edit(project.id(), project.record().revision());
        let view = self.services.views.create(edit, None, new).await?;
        let mut answer = Answer::created(record::view(&view), "delete_view", "viewId");
        if let Some(step) = answer.undo.first_mut() {
            step.arguments["projectId"] = json!(input.project_id);
        }
        Ok(answer)
    }

    pub(crate) async fn read_attachment(&self, input: args::AttachmentRef) -> ChangeResult {
        let (scope, _) = self.task(input.task_id).await?;
        let (attachments, files) = self.files()?;
        let item = attachments
            .get(self.owner, scope, input.attachment_id)
            .await?;
        if item.byte_size() > MAX_FILE_BYTES {
            return Err(large());
        }
        let bytes = files.read(&item).await?;
        let content = match image(&bytes) {
            Some(media_type) => FileContent::Image {
                media_type: media_type.into(),
                bytes,
            },
            None => match String::from_utf8(bytes) {
                Ok(text) => FileContent::Text(text),
                Err(error) => FileContent::Other {
                    media_type: item.media_type().to_owned(),
                    bytes: error.into_bytes(),
                },
            },
        };
        let mut answer = Answer::from(record::attachment(&item));
        answer.file = Some(content);
        Ok(answer)
    }

    pub(crate) async fn add_attachment(&self, input: args::AddAttachment) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        let (_, files) = self.files()?;
        let (bytes, default) = match (input.text, input.base64) {
            (Some(text), None) => (text.into_bytes(), "text/plain"),
            (None, Some(data)) => {
                let bytes = BASE64_STANDARD
                    .decode(data)
                    .map_err(|_| CallError::Arguments("base64 is not valid".into()))?;
                (bytes, "application/octet-stream")
            }
            _ => return Err(CallError::Arguments("give either text or base64".into())),
        };
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(large());
        }
        Attachment::validate_upload_name(&input.file_name)?;
        let file = NewFile {
            name: input.file_name,
            media_type: input.media_type.unwrap_or_else(|| default.to_owned()),
            bytes,
        };
        let item = files.add(self.owner, scope, file, self.now).await?;
        Ok(record::attachment(&item))
    }

    fn files(&self) -> Result<(&AttachmentService, &dyn Files), CallError> {
        match (&self.services.attachments, &self.services.files) {
            (Some(attachments), Some(files)) => Ok((attachments, files.as_ref())),
            _ => Err(unavailable("File storage").into()),
        }
    }

    pub(crate) async fn link_task(&self, input: args::LinkTask) -> ChangeResult {
        self.change_link(input, true).await
    }

    pub(crate) async fn unlink_task(&self, input: args::LinkTask) -> ChangeResult {
        self.change_link(input, false).await
    }

    async fn change_link(&self, input: args::LinkTask, add: bool) -> ChangeResult {
        let (scope, _) = self.task(input.task_id).await?;
        let link = AppLink::new(input.app.into(), input.server, input.id)?;
        let mut undo = json!({
            "taskId": input.task_id, "app": input.app, "server": link.server(), "id": link.id(),
        });
        let (change, reverse) = if add {
            (LinkChange::Add(link), "unlink_task")
        } else {
            (LinkChange::Remove(link), "link_task")
        };
        let edit = self.edit(input.task_id, input.revision);
        let work = &self.services.work;
        let revision = work.change_link(scope.parent, edit, change).await?;
        undo["revision"] = json!(revision);
        let step = (revision != input.revision).then(|| Step::new(reverse, undo));
        let record = json!({"id": input.task_id, "revision": revision});
        Ok(Answer::undone_by(record, step))
    }

    pub(crate) async fn undo_change(&self, input: args::ChangeRef) -> CallResult {
        let undone = self.undo(input.change_id).await?;
        Ok(json!({"id": undone.record, "undone": true, "skipped": undone.skipped}))
    }

    /// Takes back what still can be. Fails when that is nothing.
    pub async fn undo(&self, change: Uuid) -> Result<Undone, CallError> {
        let Some(claimed) = self.log.claim(change).await? else {
            return Err(DomainError::business_rule(
                "This change cannot be undone, or it already was.",
                "CANNOT_UNDO",
            )
            .into());
        };
        let mut errors = Vec::new();
        for step in &claimed.steps {
            // The reverse of a creation is a deletion, whether or not the grant has those tools.
            if let Err(error) = self.step(step).await {
                errors.push(error);
            }
        }
        let skipped = errors.len();
        match errors.into_iter().next() {
            Some(error) if skipped == claimed.steps.len() => {
                self.log.release(change).await?;
                Err(error)
            }
            _ => Ok(Undone {
                record: claimed.record,
                skipped,
            }),
        }
    }

    async fn step(&self, step: &Step) -> Result<(), CallError> {
        if let Some(since) = step.untouched_since
            && !self.untouched(step, since).await?
        {
            return Err(DomainError::business_rule(
                "Something was added or changed inside since. Delete it yourself if you do not need it.",
                "CHANGED_SINCE",
            )
            .into());
        }
        Box::pin(self.run(&step.tool, step.arguments.clone())).await?;
        Ok(())
    }

    async fn untouched(&self, step: &Step, since: Timestamp) -> Result<bool, CallError> {
        if let Some(task) = id(&step.arguments["taskId"]) {
            let (scope, _) = self.task(task).await?;
            return self.empty(scope).await;
        }
        let Some(project) =
            id(&step.arguments["projectId"]).filter(|_| step.tool == "delete_project")
        else {
            return Ok(true);
        };
        let mut page = PaginationOptions {
            limit: 100,
            offset: 0,
        };
        loop {
            let work = &self.services.work;
            let found = work
                .planning_tasks(self.owner, &[project], &[], page)
                .await?;
            for (parent, task) in &found.items {
                let scope = WorkScope {
                    parent: *parent,
                    item_id: task.id(),
                };
                if task.record().updated_at() > since || !self.empty(scope).await? {
                    return Ok(false);
                }
            }
            page.offset += page.limit;
            if u64::from(page.offset) >= found.total {
                return Ok(true);
            }
        }
    }

    /// Whether a task has neither comments nor files.
    async fn empty(&self, scope: WorkScope) -> Result<bool, CallError> {
        let first = PaginationOptions {
            limit: 1,
            offset: 0,
        };
        let comments = CommentScope {
            owner: self.owner,
            project: scope.parent.project_id(),
            task: scope.item_id,
        };
        if self
            .services
            .work
            .list_comments(comments, first)
            .await?
            .total
            > 0
        {
            return Ok(false);
        }
        let Some(attachments) = &self.services.attachments else {
            return Ok(true);
        };
        Ok(attachments.list(self.owner, scope, first).await?.total == 0)
    }

    pub(crate) async fn create_backup(&self, input: args::CreateBackup) -> CallResult {
        let Some(backups) = &self.services.backups else {
            return Err(unavailable("Backup storage").into());
        };
        let projects = input
            .project_ids
            .unwrap_or_else(|| self.grant.projects.clone());
        for &project in &projects {
            self.reach(project)?;
        }
        let projects = BackupProjects::new(projects)?;
        let attachments = input.include_attachments.unwrap_or(true);
        let backup = backups.create(self.owner, &projects, attachments).await?;
        serde_json::to_value(backup)
            .map_err(|error| DomainError::internal("tools.backup.invalid", error).into())
    }

    pub(crate) async fn update_tasks(&self, input: args::UpdateTasks) -> ChangeResult {
        self.reach(input.project_id)?;
        let targets = input.tasks.iter();
        let targets = targets.map(|task| (task.task_id, task.revision)).collect();
        let batch = TaskBatch::new(
            self.owner,
            self.owner,
            self.now,
            targets,
            input.status.map(Into::into),
            input.priority.map(Into::into),
        )?;
        let work = &self.services.work;
        let parent = parent(input.project_id, None);
        let mut before = BTreeMap::new();
        for task in &input.tasks {
            let task = work.get(self.owner, parent, task.task_id).await?;
            before.insert(task.id(), record::task(parent, &task));
        }
        let tasks = work.patch_tasks(input.project_id, batch).await?;
        let mut undo = Vec::new();
        let mut items = Vec::new();
        for task in &tasks {
            let after = record::task(parent, task);
            let id = json!({"taskId": task.id()});
            undo.extend(before.get(&task.id()).and_then(|before| {
                Step::restore("update_task", id, before, &after, &["status", "priority"])
            }));
            items.push(after);
        }
        Ok(Answer::undone_by(json!({"items": items}), undo))
    }

    pub(crate) async fn delete_goal(&self, input: args::GoalEdit) -> CallResult {
        self.every_project()?;
        let edit = self.edit(input.goal_id, input.revision);
        self.services.goals.delete(edit).await?;
        Ok(deleted(input.goal_id))
    }

    pub(crate) async fn delete_project(&self, input: args::ProjectEdit) -> CallResult {
        self.reach(input.project_id)?;
        let edit = self.edit(input.project_id, input.revision);
        self.services.projects.delete(edit).await?;
        Ok(deleted(input.project_id))
    }

    pub(crate) async fn delete_task(&self, input: args::TaskEdit) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        let edit = self.edit(input.task_id, input.revision);
        self.services.work.delete(scope.parent, edit).await?;
        Ok(deleted(input.task_id))
    }

    pub(crate) async fn delete_label(&self, input: args::LabelEdit) -> CallResult {
        self.label(input.label_id).await?;
        let edit = self.edit(input.label_id, input.revision);
        self.services.labels.delete(edit).await?;
        Ok(deleted(input.label_id))
    }

    pub(crate) async fn delete_view(&self, input: args::ViewEdit) -> CallResult {
        self.reach(input.project_id)?;
        let edit = self.edit(input.view_id, input.revision);
        let views = &self.services.views;
        views
            .change(input.project_id, edit, ViewChange::Delete)
            .await?;
        Ok(deleted(input.view_id))
    }
}
