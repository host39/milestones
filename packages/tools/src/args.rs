use jiff::civil::Date;
use milestones_core::{LinkApp, Priority, ProjectStatus, TaskStatus, ViewLayout};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

macro_rules! choices {
    ($name:ident = $core:ident { $($choice:ident),* }) => {
        #[derive(Clone, Copy, Debug, Deserialize, JsonSchema, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub(crate) enum $name {
            $($choice),*
        }

        impl From<$name> for $core {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$choice => Self::$choice),*
                }
            }
        }

        impl From<$core> for $name {
            fn from(value: $core) -> Self {
                match value {
                    $($core::$choice => Self::$choice),*
                }
            }
        }
    };
}

choices!(
    Status = TaskStatus {
        Todo,
        InProgress,
        Done
    }
);
choices!(
    ProjectState = ProjectStatus {
        Open,
        InProgress,
        Completed
    }
);
choices!(
    Urgency = Priority {
        Low,
        Medium,
        High,
        Urgent
    }
);
choices!(
    Layout = ViewLayout {
        Table,
        Board,
        Roadmap
    }
);

choices!(
    App = LinkApp {
        Taskies,
        Habits,
        Milestones
    }
);

/// Keep null apart from an omitted key, so a client can clear a value.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

macro_rules! arguments {
    ($($name:ident { $($(#[$meta:meta])* $field:ident: $kind:ty),* $(,)? })*) => {$(
        #[derive(Debug, Deserialize, JsonSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub(crate) struct $name {
            $($(#[$meta])* pub $field: $kind),*
        }
    )*};
}

arguments! {
    Empty {}

    Paged {
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    Filtered {
        /// Words from the title.
        filter: Option<String>,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    ListProjects {
        /// Words from the title, or terms such as status:open.
        filter: Option<String>,
        /// List archived projects instead of active ones.
        archived: Option<bool>,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    Search {
        /// Words or the beginnings of words.
        text: String,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    ChangeRef { change_id: Uuid }

    AttachmentRef { task_id: Uuid, attachment_id: Uuid }

    AddAttachment {
        task_id: Uuid,
        file_name: String,
        /// Such as text/markdown or image/png.
        media_type: Option<String>,
        /// The content of a text file. Give either text or base64.
        text: Option<String>,
        /// The content of any other file.
        base64: Option<String>,
    }

    LinkTask {
        task_id: Uuid,
        /// The revision last read. The call fails when the task has changed since.
        revision: i64,
        app: App,
        /// The HTTPS address of the other server, without a trailing slash.
        server: String,
        /// The ID of the record there.
        id: String,
    }

    ProjectRef { project_id: Uuid }
    GoalRef { goal_id: Uuid }
    TaskRef { task_id: Uuid }

    ProjectPaged {
        project_id: Uuid,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    TaskPaged {
        task_id: Uuid,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    FieldPaged {
        project_id: Uuid,
        field_id: Uuid,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    ListTasks {
        project_id: Uuid,
        /// List the subtasks of this task.
        parent_task_id: Option<Uuid>,
        /// Words from the title and terms such as is:open, status:inProgress, priority:high or due:<@today.
        filter: Option<String>,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    RunView {
        project_id: Uuid,
        view_id: Uuid,
        /// Replaces the saved filter for this call.
        filter: Option<String>,
        #[schemars(range(min = 1, max = 50))]
        limit: Option<u32>,
        #[schemars(range(max = 10_000))]
        offset: Option<u32>,
    }

    FieldValueRef { task_id: Uuid, field_id: Uuid }

    CreateGoal { title: String, description: Option<String> }

    UpdateGoal {
        goal_id: Uuid,
        /// The revision last read. The call fails when the goal has changed since.
        revision: i64,
        /// Place among its siblings, lowest first.
        order: Option<u32>,
        title: Option<String>,
        /// Markdown.
        description: Option<String>,
    }

    CreateProject {
        title: String,
        description: Option<String>,
        /// Markdown.
        readme: Option<String>,
        goal_id: Option<Uuid>,
        #[schemars(with = "Option<String>")]
        start: Option<Date>,
        #[schemars(with = "Option<String>")]
        end: Option<Date>,
    }

    CopyProject {
        /// The project to copy.
        project_id: Uuid,
        /// Title of the new project.
        title: String,
        goal_id: Option<Uuid>,
        #[schemars(with = "Option<String>")]
        start: Option<Date>,
        #[schemars(with = "Option<String>")]
        end: Option<Date>,
        /// Copy the tasks and subtasks too. At most 500.
        include_tasks: Option<bool>,
    }

    UpdateProject {
        project_id: Uuid,
        /// Set to true only after the account owner confirms giving new people access.
        confirm_sharing: Option<bool>,
        /// The revision last read. The call fails when the project has changed since.
        revision: i64,
        title: Option<String>,
        description: Option<String>,
        /// Markdown.
        readme: Option<String>,
        status: Option<ProjectState>,
        archived: Option<bool>,
        /// Null takes the project out of its goal. A change needs access to every project.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<Uuid>")]
        goal_id: Option<Option<Uuid>>,
        /// A date such as 2027-01-31. Null clears it.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<String>")]
        start: Option<Option<Date>>,
        /// A date such as 2027-01-31. Null clears it.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<String>")]
        end: Option<Option<Date>>,
    }

    CreateTask {
        project_id: Uuid,
        parent_task_id: Option<Uuid>,
        title: String,
        /// Markdown.
        description: Option<String>,
        status: Option<Status>,
        priority: Option<Urgency>,
        /// A date such as 2027-01-31.
        #[schemars(with = "Option<String>")]
        start: Option<Date>,
        /// The due date.
        #[schemars(with = "Option<String>")]
        end: Option<Date>,
        /// Points.
        estimate: Option<f64>,
    }

    MoveTask {
        task_id: Uuid,
        /// Set to true only after the account owner confirms giving new people access.
        confirm_sharing: Option<bool>,
        /// The revision last read. The call fails when the task has changed since.
        revision: i64,
        /// The project to move the task to.
        project_id: Uuid,
    }

    UpdateTask {
        task_id: Uuid,
        /// The revision last read. The call fails when the task has changed since.
        revision: i64,
        /// Place among its siblings, lowest first.
        order: Option<u32>,
        title: Option<String>,
        /// Markdown.
        description: Option<String>,
        status: Option<Status>,
        priority: Option<Urgency>,
        /// A date such as 2027-01-31. Null clears it.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<String>")]
        start: Option<Option<Date>>,
        /// The due date. Null clears it.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<String>")]
        end: Option<Option<Date>>,
        /// Points. Null clears them.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<f64>")]
        estimate: Option<Option<f64>>,
        /// Null clears the tracked time.
        #[serde(default, deserialize_with = "present")]
        #[schemars(with = "Option<u32>")]
        tracked_minutes: Option<Option<u32>>,
    }

    AddComment { task_id: Uuid, body: String }

    SetFieldValue {
        task_id: Uuid,
        field_id: Uuid,
        /// The task's revision last read.
        revision: i64,
        /// Text, a number, a date such as 2027-01-31, or the ID of a choice or iteration. Null clears it.
        #[serde(deserialize_with = "Option::deserialize")]
        #[schemars(required)]
        value: Option<FieldInput>,
    }

    CreateLabel {
        project_id: Option<Uuid>,
        name: String,
        /// Red, green and blue.
        color: [u8; 3],
        description: Option<String>,
    }

    AssignLabel { task_id: Uuid, label_id: Uuid }

    UnassignLabel {
        task_id: Uuid,
        /// From the labels of get_task.
        assignment_id: Uuid,
        revision: i64,
    }

    AddDependency { blocker: Item, blocked: Item }
    DependencyRef { dependency_id: Uuid, revision: i64 }

    CreateView {
        project_id: Uuid,
        title: String,
        layout: Layout,
        /// The same syntax as list_tasks.
        filter: Option<String>,
    }

    CreateBackup {
        /// Every project in this connection's access when omitted.
        project_ids: Option<Vec<Uuid>>,
        /// Defaults to true.
        include_attachments: Option<bool>,
    }

    Target { task_id: Uuid, revision: i64 }

    UpdateTasks {
        project_id: Uuid,
        #[schemars(length(min = 1, max = 50))]
        tasks: Vec<Target>,
        status: Option<Status>,
        priority: Option<Urgency>,
    }

    GoalEdit { goal_id: Uuid, revision: i64 }
    ProjectEdit { project_id: Uuid, revision: i64 }
    TaskEdit { task_id: Uuid, revision: i64 }
    LabelEdit { label_id: Uuid, revision: i64 }
    ViewEdit { project_id: Uuid, view_id: Uuid, revision: i64 }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum FieldInput {
    Number(f64),
    Text(String),
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Item {
    ProjectId(Uuid),
    TaskId(Uuid),
}
