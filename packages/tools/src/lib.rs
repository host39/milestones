//! Planning tools, resources and prompts for AI clients connected over MCP.
//!
//! Every call is limited to one account and to the access that account granted. The adapter
//! authenticates the caller, records changes and handles the transport.

mod args;
mod prompts;
mod read;
mod record;
mod resources;
mod write;

use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::McpGrant;
use milestones_core::{
    AttachmentService, BackupProjects, CopyService, DEFAULT_PAGE_SIZE, DependencyId,
    DependencyService, DomainError, DomainResult, Edit, FieldService, GoalService, LabelScope,
    LabelService, PaginationOptions, ProjectService, SearchService, ViewService, WorkHeader,
    WorkScope, WorkService,
};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

pub use crate::prompts::{prompt, prompts};
pub use crate::resources::{resource_templates, resources};

const MAX_PAGE_SIZE: u32 = 50;
const MAX_OFFSET: u32 = 10_000;

/// What a tool can do to the account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Read,
    Write,
    /// Deletes records or changes many at once.
    Destructive,
}

pub struct Tool {
    pub name: &'static str,
    pub access: Access,
    description: &'static str,
    schema: fn() -> Value,
}

impl Tool {
    /// The entry that MCP clients receive from `tools/list`.
    pub fn definition(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": (self.schema)(),
            "annotations": {
                "readOnlyHint": self.access == Access::Read,
                "destructiveHint": self.access == Access::Destructive,
                "openWorldHint": false,
            },
        })
    }
}

fn schema<T: JsonSchema>() -> Value {
    let mut schema = SchemaSettings::draft2020_12()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>();
    schema.remove("title");
    schema.into()
}

macro_rules! tools {
    ($($access:ident $name:ident($args:ty): $description:literal;)*) => {
        const TOOLS: &[Tool] = &[$(Tool {
            name: stringify!($name),
            access: Access::$access,
            description: $description,
            schema: schema::<$args>,
        }),*];

        impl Toolbox<'_> {
            async fn run(&self, name: &str, arguments: Value) -> Result<Value, CallError> {
                match name {
                    $(stringify!($name) => Box::pin(self.$name(parse(arguments)?)).await,)*
                    _ => Err(CallError::UnknownTool),
                }
            }
        }
    };
}

tools! {
    Read list_projects(args::ListProjects): "List projects with their status, dates and goal. Archived projects are listed separately.";
    Read get_project(args::ProjectRef): "Read one project with its description, README, revision and task progress.";
    Read list_goals(args::Filtered): "List goals. Needs access to every project.";
    Read get_goal(args::GoalRef): "Read one goal with its description, revision and project counts. Needs access to every project.";
    Read list_tasks(args::ListTasks): "List the tasks of a project, or the subtasks of one task, optionally filtered.";
    Read get_task(args::TaskRef): "Read one task or subtask with its description, revision and assigned labels.";
    Read list_open_tasks(args::Paged): "List unfinished tasks across the projects this connection can use.";
    Read search(args::Search): "Find goals, projects and tasks by words in their titles.";
    Read list_dependencies(args::ProjectPaged): "List which tasks of a project block other tasks.";
    Read list_schedule_warnings(args::Paged): "List blocked work that starts before the work blocking it ends.";
    Read list_fields(args::ProjectPaged): "List the custom fields of a project, with the choices of select fields.";
    Read list_iterations(args::FieldPaged): "List the iterations of an iteration field.";
    Read get_field_value(args::FieldValueRef): "Read a task's value for one custom field.";
    Read list_views(args::ProjectPaged): "List the saved table, board and roadmap views of a project.";
    Read run_view(args::RunView): "List the tasks that a saved view shows, using its filter and order.";
    Read list_labels(args::ProjectPaged): "List the labels that tasks of a project can use.";
    Read list_comments(args::TaskPaged): "List the comments on a task, newest first.";
    Read list_attachments(args::TaskPaged): "List the names and sizes of the files attached to a task.";
    Read get_backup(args::Empty): "Read the state of the latest backup.";
    Write create_goal(args::CreateGoal): "Create a goal. Needs access to every project.";
    Write update_goal(args::UpdateGoal): "Change a goal. Needs access to every project.";
    Write create_project(args::CreateProject): "Create a project. Needs access to every project.";
    Write copy_project(args::CopyProject): "Create a project like an existing one, with its description, README, fields, views and labels, and optionally its tasks as new work. Needs access to every project.";
    Write update_project(args::UpdateProject): "Change a project's details, status or goal, or archive and restore it.";
    Write create_task(args::CreateTask): "Create a task, or a subtask when parentTaskId is given.";
    Write update_task(args::UpdateTask): "Change a task or subtask, including its status, priority and dates.";
    Write move_task(args::MoveTask): "Move a task with its subtasks to another project. Labels and custom field values of the first project are removed.";
    Write add_comment(args::AddComment): "Comment on a task as the account owner.";
    Write set_field_value(args::SetFieldValue): "Set or clear a task's value for one custom field.";
    Write create_label(args::CreateLabel): "Create a label for one project, or a shared one when projectId is omitted.";
    Write assign_label(args::AssignLabel): "Add a label to a task.";
    Write unassign_label(args::UnassignLabel): "Remove a label from a task. The label itself stays.";
    Write add_dependency(args::AddDependency): "Record that one task or project blocks another.";
    Write remove_dependency(args::DependencyRef): "Remove a dependency between two items.";
    Write create_view(args::CreateView): "Save a table, board or roadmap view in a project.";
    Write create_backup(args::CreateBackup): "Start a backup that the owner can download from Milestones.";
    Destructive update_tasks(args::UpdateTasks): "Set the status or priority of up to 50 tasks of a project at once.";
    Destructive delete_goal(args::GoalEdit): "Delete a goal. Its projects stay. Needs access to every project.";
    Destructive delete_project(args::ProjectEdit): "Delete a project.";
    Destructive delete_task(args::TaskEdit): "Delete a task or subtask.";
    Destructive delete_label(args::LabelEdit): "Delete a label.";
    Destructive delete_view(args::ViewEdit): "Delete a saved view. Its tasks stay.";
}

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("Unknown tool.")]
    UnknownTool,
    #[error("Unknown resource.")]
    UnknownResource,
    #[error("Invalid arguments: {0}")]
    Arguments(String),
    /// Says the same for records that do not exist, so a connection cannot probe for others.
    #[error("This item does not exist or is outside this connection's access.")]
    OutOfReach,
    #[error("This needs access to every project. Change it in the MCP settings of Milestones.")]
    EveryProject,
    #[error("{0}")]
    Domain(DomainError),
}

impl From<DomainError> for CallError {
    fn from(error: DomainError) -> Self {
        match error {
            DomainError::EntityNotFound { .. } => Self::OutOfReach,
            error => Self::Domain(error),
        }
    }
}

type CallResult = Result<Value, CallError>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupState {
    pub id: Uuid,
    pub status: String,
    pub requested_at: String,
    pub size_bytes: Option<i64>,
    /// None for a backup of the whole account.
    pub selected_projects: Option<i32>,
    pub include_attachments: bool,
}

#[async_trait]
pub trait Backups: Send + Sync {
    async fn create(
        &self,
        owner: Uuid,
        projects: Option<&BackupProjects>,
        include_attachments: bool,
    ) -> DomainResult<BackupState>;
    async fn current(&self, owner: Uuid) -> DomainResult<Option<BackupState>>;
}

pub struct Services {
    pub projects: Arc<ProjectService>,
    pub copies: Arc<CopyService>,
    pub goals: Arc<GoalService>,
    pub work: Arc<WorkService>,
    pub dependencies: Arc<DependencyService>,
    pub fields: Arc<FieldService>,
    pub views: Arc<ViewService>,
    pub labels: Arc<LabelService>,
    pub search: Arc<SearchService>,
    /// None while the deployment has no file storage.
    pub attachments: Option<Arc<AttachmentService>>,
    pub backups: Option<Arc<dyn Backups>>,
}

/// The tools of one authenticated request.
pub struct Toolbox<'a> {
    pub services: &'a Services,
    pub owner: Uuid,
    pub grant: &'a McpGrant,
    /// The credential may change data.
    pub writable: bool,
    pub now: Timestamp,
}

impl Toolbox<'_> {
    pub fn tools(&self) -> impl Iterator<Item = &'static Tool> {
        TOOLS.iter().filter(|tool| self.offers(tool.access))
    }

    /// Find an offered tool. The others stay unknown to the client.
    pub fn find(&self, name: &str) -> Result<&'static Tool, CallError> {
        self.tools()
            .find(|tool| tool.name == name)
            .ok_or(CallError::UnknownTool)
    }

    pub async fn call(&self, tool: &Tool, arguments: Value) -> CallResult {
        if !self.offers(tool.access) {
            return Err(CallError::UnknownTool);
        }
        self.run(tool.name, arguments).await
    }

    fn offers(&self, access: Access) -> bool {
        match access {
            Access::Read => true,
            Access::Write => self.writable,
            Access::Destructive => self.writable && self.grant.allow_destructive,
        }
    }

    fn reach(&self, project: Uuid) -> Result<(), CallError> {
        self.reaches(project)
            .then_some(())
            .ok_or(CallError::OutOfReach)
    }

    fn reaches(&self, project: Uuid) -> bool {
        self.grant.projects.binary_search(&project).is_ok()
    }

    fn every_project(&self) -> Result<(), CallError> {
        self.grant
            .every_project
            .then_some(())
            .ok_or(CallError::EveryProject)
    }

    async fn task(&self, id: Uuid) -> Result<(WorkScope, WorkHeader), CallError> {
        let (parent, task) = self.services.work.lookup(self.owner, id).await?;
        self.reach(parent.project_id())?;
        Ok((
            WorkScope {
                parent,
                item_id: id,
            },
            task,
        ))
    }

    /// Check a label before changing it. Shared labels affect every project.
    async fn label(&self, id: Uuid) -> Result<(), CallError> {
        match self.services.labels.get(self.owner, id).await?.scope() {
            LabelScope::Project(project) => self.reach(project),
            LabelScope::Shared => self.every_project(),
        }
    }

    async fn reaches_item(&self, item: DependencyId) -> Result<bool, CallError> {
        match item {
            DependencyId::Project(id) => Ok(self.reaches(id)),
            DependencyId::Task(id) | DependencyId::Subtask(id) => match self.task(id).await {
                Ok(_) => Ok(true),
                Err(CallError::OutOfReach) => Ok(false),
                Err(error) => Err(error),
            },
        }
    }

    fn edit(&self, id: Uuid, revision: i64) -> Edit {
        Edit {
            owner: self.owner,
            actor: self.owner,
            id,
            expected_revision: revision,
            at: self.now,
        }
    }
}

fn parse<T: DeserializeOwned>(arguments: Value) -> Result<T, CallError> {
    serde_json::from_value(arguments).map_err(|error| CallError::Arguments(error.to_string()))
}

fn page(limit: Option<u32>, offset: Option<u32>) -> Result<PaginationOptions, CallError> {
    let page = PaginationOptions {
        limit: limit.unwrap_or(DEFAULT_PAGE_SIZE),
        offset: offset.unwrap_or(0),
    };
    if !(1..=MAX_PAGE_SIZE).contains(&page.limit) || page.offset > MAX_OFFSET {
        return Err(CallError::Arguments(format!(
            "use a limit of 1 to {MAX_PAGE_SIZE} and an offset of at most {MAX_OFFSET}"
        )));
    }
    Ok(page)
}

/// A page may hold fewer items than its limit, because items out of reach are left out.
fn listing(items: Vec<Value>, page: PaginationOptions, total: u64) -> Value {
    let next = page.offset + page.limit;
    let more = u64::from(next) < total && next <= MAX_OFFSET;
    json!({"items": items, "nextOffset": more.then_some(next)})
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn definitions_are_unique_closed_objects() {
        let names: BTreeSet<_> = TOOLS.iter().map(|tool| tool.name).collect();
        assert_eq!(names.len(), TOOLS.len());
        for tool in TOOLS {
            let definition = tool.definition();
            let schema = &definition["inputSchema"];
            assert_eq!(schema["type"], "object", "{}", tool.name);
            assert_eq!(schema["additionalProperties"], false, "{}", tool.name);
            assert!(!schema.to_string().contains("$ref"), "{}", tool.name);
        }
    }

    #[test]
    fn pages_stop_at_the_end_and_at_the_offset_limit() {
        let first = page(Some(20), None).expect("first page");
        assert_eq!(listing(vec![], first, 21)["nextOffset"], 20);
        assert_eq!(listing(vec![], first, 20)["nextOffset"], Value::Null);
        let last = page(Some(50), Some(MAX_OFFSET)).expect("last page");
        assert_eq!(listing(vec![], last, 50_000)["nextOffset"], Value::Null);
        for (limit, offset) in [(0, 0), (51, 0), (1, MAX_OFFSET + 1)] {
            assert!(page(Some(limit), Some(offset)).is_err());
        }
    }
}
