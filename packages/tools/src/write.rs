use milestones_core::{
    BackupProjects, DependencyScope, DomainError, Estimate, FieldType, FieldValue, GoalPatch,
    LabelFields, LabelScope, NewView, Presentation, ProjectCopy, ProjectFields, ProjectPatch,
    Schedule, TaskBatch, TaskDetails, TaskStatus, ViewChange, WorkFields, WorkParent, WorkPatch,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::args::{self, FieldInput, Item};
use crate::read::{parent, unavailable};
use crate::{CallError, CallResult, Toolbox, record};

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

impl Toolbox<'_> {
    pub(crate) async fn create_goal(&self, input: args::CreateGoal) -> CallResult {
        self.every_project()?;
        let presentation = Presentation {
            description: input.description.unwrap_or_default(),
            ..Default::default()
        };
        let goals = &self.services.goals;
        let goal = goals
            .create(self.owner, None, self.now, &input.title, presentation, 0)
            .await?;
        Ok(record::goal_details(&goal))
    }

    pub(crate) async fn update_goal(&self, input: args::UpdateGoal) -> CallResult {
        self.every_project()?;
        let patch = GoalPatch {
            order: input.order,
            title: input.title,
            description: input.description,
            ..Default::default()
        };
        let edit = self.edit(input.goal_id, input.revision);
        let goal = self.services.goals.update(edit, patch).await?;
        Ok(record::goal_details(&goal))
    }

    pub(crate) async fn create_project(&self, input: args::CreateProject) -> CallResult {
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
        Ok(record::project_details(&project))
    }

    pub(crate) async fn copy_project(&self, input: args::CopyProject) -> CallResult {
        self.every_project()?;
        self.reach(input.project_id)?;
        let copy = ProjectCopy {
            source: input.project_id,
            title: input.title,
            goal_id: input.goal_id,
            schedule: Schedule::new(input.start, input.end)?,
            tasks: input.include_tasks.unwrap_or(false),
        };
        let project = self.services.copies.copy(self.owner, copy).await?;
        Ok(record::project_details(&project))
    }

    pub(crate) async fn update_project(&self, input: args::UpdateProject) -> CallResult {
        self.reach(input.project_id)?;
        if input.goal_id.is_some() {
            self.every_project()?;
        }
        let patch = ProjectPatch {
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
        let edit = self.edit(input.project_id, input.revision);
        let project = self.services.projects.update(edit, patch).await?;
        Ok(record::project_details(&project))
    }

    pub(crate) async fn create_task(&self, input: args::CreateTask) -> CallResult {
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
        Ok(record::task_details(parent, &task))
    }

    pub(crate) async fn update_task(&self, input: args::UpdateTask) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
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
        Ok(record::task_details(scope.parent, &task))
    }

    pub(crate) async fn move_task(&self, input: args::MoveTask) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        self.reach(input.project_id)?;
        let WorkParent::Project(source) = scope.parent else {
            return Err(CallError::Arguments(
                "a subtask moves with its task, so name the task".into(),
            ));
        };
        let edit = self.edit(input.task_id, input.revision);
        let work = &self.services.work;
        let task = work.relocate(source, input.project_id, edit).await?;
        Ok(record::task_details(
            WorkParent::Project(input.project_id),
            &task,
        ))
    }

    pub(crate) async fn add_comment(&self, input: args::AddComment) -> CallResult {
        let scope = self.comments(input.task_id).await?;
        let work = &self.services.work;
        let comment = work
            .post_comment(scope, self.owner, input.body, self.now)
            .await?;
        Ok(record::comment(&comment))
    }

    pub(crate) async fn set_field_value(&self, input: args::SetFieldValue) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        let project = scope.parent.project_id();
        let fields = &self.services.fields;
        let field = fields.get(self.owner, project, input.field_id).await?;
        let value = input
            .value
            .map(|value| field_value(field.field_type(), value))
            .transpose()?;
        let revision = fields
            .set_value(
                project,
                field.id(),
                field.record().revision(),
                self.edit(input.task_id, input.revision),
                value.as_ref(),
            )
            .await?;
        Ok(json!({
            "value": value.as_ref().map(record::field_value), "taskRevision": revision,
        }))
    }

    pub(crate) async fn create_label(&self, input: args::CreateLabel) -> CallResult {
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
        Ok(record::label(&label))
    }

    pub(crate) async fn assign_label(&self, input: args::AssignLabel) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        let labels = &self.services.labels;
        let assignment = labels
            .assign(self.owner, scope, input.label_id, None, self.now)
            .await?;
        Ok(record::assignment(&assignment))
    }

    pub(crate) async fn unassign_label(&self, input: args::UnassignLabel) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        let edit = self.edit(input.assignment_id, input.revision);
        self.services.labels.unassign(scope, edit).await?;
        Ok(deleted(input.assignment_id))
    }

    pub(crate) async fn add_dependency(&self, input: args::AddDependency) -> CallResult {
        let (blocker, blocked) =
            tokio::try_join!(self.item(input.blocker), self.item(input.blocked))?;
        let dependencies = &self.services.dependencies;
        let dependency = dependencies
            .create(self.owner, blocker, blocked, None, self.now)
            .await?;
        Ok(record::dependency(&dependency))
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

    pub(crate) async fn remove_dependency(&self, input: args::DependencyRef) -> CallResult {
        let id = input.dependency_id;
        let dependencies = &self.services.dependencies;
        let dependency = dependencies.get(self.owner, id).await?;
        if !self.reaches_item(dependency.blocker()).await?
            || !self.reaches_item(dependency.blocked()).await?
        {
            return Err(CallError::OutOfReach);
        }
        dependencies.delete(self.edit(id, input.revision)).await?;
        Ok(deleted(id))
    }

    pub(crate) async fn create_view(&self, input: args::CreateView) -> CallResult {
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
        Ok(record::view(&view))
    }

    pub(crate) async fn create_backup(&self, input: args::CreateBackup) -> CallResult {
        let Some(backups) = &self.services.backups else {
            return Err(unavailable("Backup storage").into());
        };
        let projects = match input.project_ids {
            Some(projects) => Some(projects),
            None if self.grant.every_project => None,
            None => Some(self.grant.projects.clone()),
        };
        for project in projects.iter().flatten() {
            self.reach(*project)?;
        }
        let projects = projects.map(BackupProjects::new).transpose()?;
        let attachments = input.include_attachments.unwrap_or(true);
        let backup = backups
            .create(self.owner, projects.as_ref(), attachments)
            .await?;
        serde_json::to_value(backup)
            .map_err(|error| DomainError::internal("tools.backup.invalid", error).into())
    }

    pub(crate) async fn update_tasks(&self, input: args::UpdateTasks) -> CallResult {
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
        let tasks = work.patch_tasks(input.project_id, batch).await?;
        let parent = parent(input.project_id, None);
        let tasks: Vec<_> = tasks
            .iter()
            .map(|task| record::task(parent, task))
            .collect();
        Ok(json!({"items": tasks}))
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
