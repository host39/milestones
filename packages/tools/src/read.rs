use jiff::tz::Offset;
use milestones_core::{
    CommentScope, DomainError, FieldType, GoalFilter, PaginationOptions, ProjectFilter,
    ProjectScope, Role, Shared, TaskFilter, ViewFilter, WorkParent,
};
use serde_json::json;
use uuid::Uuid;

use crate::{CallError, CallResult, Toolbox, args, listing, page, record};

/// More labels than a task shows in the app at once.
pub(crate) const TASK_LABELS: PaginationOptions = PaginationOptions {
    limit: 50,
    offset: 0,
};

impl Toolbox<'_> {
    pub(crate) async fn list_projects(&self, input: args::ListProjects) -> CallResult {
        let page = page(input.limit, input.offset)?;
        let filter = ProjectFilter::parse_at(input.filter.as_deref().unwrap_or(""), self.now)
            .map_err(DomainError::from)?;
        let found = self
            .services
            .projects
            .list(
                self.owner,
                ProjectScope::Projects(self.grant.projects.clone()),
                input.archived.unwrap_or(false),
                &filter,
                page,
            )
            .await?;
        let items = found.items.iter().map(record::project).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn get_project(&self, input: args::ProjectRef) -> CallResult {
        let id = input.project_id;
        self.reach(id)?;
        let (project, progress) = tokio::try_join!(
            self.services.projects.get(self.owner, id),
            self.services
                .work
                .progress(self.owner, WorkParent::Project(id))
        )?;
        let mut result = record::project_details(&project);
        result["progress"] = json!({"done": progress.done, "total": progress.total});
        self.describe_sharing(Shared::Project(id), &mut result)
            .await?;
        Ok(result)
    }

    pub(crate) async fn list_goals(&self, input: args::Filtered) -> CallResult {
        self.every_project()?;
        let page = page(input.limit, input.offset)?;
        let filter = GoalFilter::parse_at(input.filter.as_deref().unwrap_or(""), self.now)
            .map_err(DomainError::from)?;
        let found = self.services.goals.list(self.owner, &filter, page).await?;
        let items = found.items.iter().map(record::goal).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn get_goal(&self, input: args::GoalRef) -> CallResult {
        self.every_project()?;
        let (goal, counts) = tokio::try_join!(
            self.services.goals.get(self.owner, input.goal_id),
            self.services
                .projects
                .assistant_counts(self.owner, input.goal_id)
        )?;
        let mut result = record::goal_details(&goal);
        result["projectCounts"] = json!({
            "open": counts.open, "inProgress": counts.in_progress, "completed": counts.completed,
        });
        self.describe_sharing(Shared::Goal(input.goal_id), &mut result)
            .await?;
        Ok(result)
    }

    async fn describe_sharing(
        &self,
        target: Shared,
        result: &mut serde_json::Value,
    ) -> Result<(), CallError> {
        let members = self.services.sharing.members(self.owner, target).await?;
        let accounts: Vec<_> = members
            .iter()
            .filter(|member| member.role != Role::Owner && member.invited_as.is_none())
            .map(|member| member.account)
            .collect();
        let names = self.services.people.names(&accounts).await?;
        let joined: Vec<_> = members
            .iter()
            .filter(|member| accounts.contains(&member.account) && member.invited_as.is_none())
            .map(|member| {
                json!({
                    "id": member.account,
                    "name": names.get(&member.account),
                    "role": member.role.as_str(),
                })
            })
            .collect();
        result["sharedWith"] = json!(joined);
        result["hasPendingInvitations"] =
            json!(members.iter().any(|member| member.invited_as.is_some()));
        Ok(())
    }

    pub(crate) async fn list_tasks(&self, input: args::ListTasks) -> CallResult {
        self.reach(input.project_id)?;
        let page = page(input.limit, input.offset)?;
        let parent = parent(input.project_id, input.parent_task_id);
        let filter = TaskFilter::parse_at(input.filter.as_deref().unwrap_or(""), self.now)
            .map_err(DomainError::from)?
            .seen_by(self.owner);
        let found = self
            .services
            .work
            .filtered(self.owner, parent, filter, page)
            .await?;
        let items = found.items.iter();
        let items = items.map(|task| record::task(parent, task)).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn get_task(&self, input: args::TaskRef) -> CallResult {
        let (scope, task) = self.task(input.task_id).await?;
        let labels = self
            .services
            .labels
            .assignments(self.owner, scope, TASK_LABELS)
            .await?;
        let mut result = record::task_details(scope.parent, &task);
        result["labels"] = labels.items.iter().map(record::assignment).collect();
        Ok(result)
    }

    pub(crate) async fn list_open_tasks(&self, input: args::Paged) -> CallResult {
        let page = page(input.limit, input.offset)?;
        let found = self
            .services
            .work
            .own_open_tasks(self.owner, &self.grant.projects, page)
            .await?;
        let items = found
            .items
            .iter()
            .map(|(parent, task)| record::task(*parent, task))
            .collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn search(&self, input: args::Search) -> CallResult {
        let page = page(input.limit, input.offset)?;
        let search = &self.services.search;
        let found = search
            .search_scoped(
                self.owner,
                &input.text,
                &self.grant.projects,
                self.grant.every_project,
                page,
            )
            .await?;
        let items = found.items.iter().map(record::hit).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_dependencies(&self, input: args::ProjectPaged) -> CallResult {
        self.reach(input.project_id)?;
        let page = page(input.limit, input.offset)?;
        let found = self
            .services
            .dependencies
            .project_task_dependencies(self.owner, input.project_id, page)
            .await?;
        let items = found.items.iter().map(record::dependency).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_schedule_warnings(&self, input: args::Paged) -> CallResult {
        let page = page(input.limit, input.offset)?;
        let dependencies = &self.services.dependencies;
        let found = dependencies
            .project_schedule_warnings(self.owner, &self.grant.projects, page)
            .await?;
        let items = found
            .items
            .iter()
            .map(|warning| {
                json!({
                    "dependency": record::dependency(&warning.dependency),
                    "blockerEnd": warning.blocker_finish,
                    "blockedStart": warning.blocked_start,
                })
            })
            .collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_fields(&self, input: args::ProjectPaged) -> CallResult {
        let project = input.project_id;
        self.reach(project)?;
        let page = page(input.limit, input.offset)?;
        let fields = &self.services.fields;
        let found = fields.list(self.owner, project, page).await?;
        let mut items = Vec::with_capacity(found.items.len());
        for field in &found.items {
            let options = if field.field_type() == FieldType::SingleSelect {
                Some(fields.options(self.owner, project, field.id()).await?.1)
            } else {
                None
            };
            items.push(record::field(field, options.as_deref()));
        }
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_iterations(&self, input: args::FieldPaged) -> CallResult {
        self.reach(input.project_id)?;
        let page = page(input.limit, input.offset)?;
        let (_, found) = self
            .services
            .fields
            .iterations(self.owner, input.project_id, input.field_id, page)
            .await?;
        let items = found.items.iter().map(record::iteration).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn get_field_value(&self, input: args::FieldValueRef) -> CallResult {
        let (scope, _) = self.task(input.task_id).await?;
        let (revision, value) = self
            .services
            .fields
            .value(
                self.owner,
                scope.parent.project_id(),
                input.task_id,
                input.field_id,
            )
            .await?;
        Ok(json!({
            "value": value.as_ref().map(record::field_value),
            "taskRevision": revision,
        }))
    }

    pub(crate) async fn list_views(&self, input: args::ProjectPaged) -> CallResult {
        self.reach(input.project_id)?;
        let page = page(input.limit, input.offset)?;
        let views = &self.services.views;
        let found = views.list(self.owner, input.project_id, page).await?;
        let items = found.items.iter().map(record::view).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn run_view(&self, input: args::RunView) -> CallResult {
        let project = input.project_id;
        self.reach(project)?;
        let page = page(input.limit, input.offset)?;
        let today = Offset::UTC.to_datetime(self.now).date();
        let filter = ViewFilter::parse(input.filter.as_deref(), today, self.owner)?;
        let (_, found) = self
            .services
            .views
            .tasks(self.owner, project, input.view_id, filter, page)
            .await?;
        let items = found.items.iter();
        let items = items
            .map(|task| record::task(WorkParent::Project(project), task))
            .collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_labels(&self, input: args::ProjectPaged) -> CallResult {
        self.reach(input.project_id)?;
        let page = page(input.limit, input.offset)?;
        let labels = &self.services.labels;
        let found = labels
            .available(self.owner, input.project_id, Role::Viewer, page)
            .await?;
        let items = found.items.iter().map(record::label).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_comments(&self, input: args::TaskPaged) -> CallResult {
        let page = page(input.limit, input.offset)?;
        let scope = self.comments(input.task_id).await?;
        let found = self.services.work.list_comments(scope, page).await?;
        let accounts: Vec<_> = found.items.iter().map(|comment| comment.author).collect();
        let names = self.services.people.names(&accounts).await?;
        let items = found
            .items
            .iter()
            .map(|comment| {
                record::comment(
                    comment,
                    names.get(&comment.author).map(String::as_str),
                    self.owner,
                )
            })
            .collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_attachments(&self, input: args::TaskPaged) -> CallResult {
        let page = page(input.limit, input.offset)?;
        let (scope, _) = self.task(input.task_id).await?;
        let Some(attachments) = &self.services.attachments else {
            return Err(unavailable("File storage").into());
        };
        let found = attachments.list(self.owner, scope, page).await?;
        let items = found.items.iter().map(record::attachment).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn list_taskies_links(&self, input: args::ProjectPaged) -> CallResult {
        self.reach(input.project_id)?;
        let page = page(input.limit, input.offset)?;
        let taskies = &self.services.taskies;
        let found = taskies.linked(self.owner, input.project_id, page).await?;
        let items = found.items.iter().map(record::linked).collect();
        Ok(listing(items, page, found.total))
    }

    pub(crate) async fn get_backup(&self, _: args::Empty) -> CallResult {
        let Some(backups) = &self.services.backups else {
            return Err(unavailable("Backup storage").into());
        };
        let backup = backups.current(self.owner, &self.grant.projects).await?;
        Ok(json!({"backup": backup}))
    }

    pub(crate) async fn comments(&self, task: Uuid) -> Result<CommentScope, CallError> {
        let (scope, _) = self.task(task).await?;
        Ok(CommentScope {
            owner: self.owner,
            project: scope.parent.project_id(),
            task,
        })
    }
}

pub(crate) fn parent(project_id: Uuid, task: Option<Uuid>) -> WorkParent {
    task.map_or(WorkParent::Project(project_id), |task_id| {
        WorkParent::Task {
            project_id,
            task_id,
        }
    })
}

pub(crate) fn unavailable(what: &str) -> DomainError {
    DomainError::business_rule(
        format!("{what} is turned off on this server."),
        "STORAGE_UNAVAILABLE",
    )
}
