//! A question to the assistant about something the server cannot read.

use axum::response::IntoResponse;
use milestones_contracts::{
    ProviderContextChatRequest, ProviderGoalChatRequest, ProviderProjectChatRequest,
    ProviderTaskChatRequest, ProviderViewChatRequest,
};
use milestones_core::{DomainError, WorkParent, WorkScope};
use milestones_planning::assistant::{Subject, context};
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::engine::Engine;
use crate::fault::Fault;
use crate::server::{Call, Payload, Reply, Server};

fn missing() -> Fault {
    DomainError::not_found("Resource", "chat").into()
}

/// Reads what is between `/api/v1/ai/` and `/chat`.
fn read_path(path: &str) -> Result<Subject, Fault> {
    let id = |text: &str| text.parse::<Uuid>().map_err(|_| missing());
    let about = path
        .strip_prefix("/api/v1/ai/")
        .and_then(|path| path.strip_suffix("/chat"))
        .ok_or_else(missing)?;
    Ok(match about.split('/').collect::<Vec<_>>()[..] {
        ["goals", goal] => Subject::Goal(id(goal)?),
        ["projects", project] => Subject::Project(id(project)?),
        ["projects", project, "views", view] => Subject::View {
            project: id(project)?,
            view: id(view)?,
        },
        ["projects", project, "tasks", task] => Subject::Task(WorkScope {
            parent: WorkParent::Project(id(project)?),
            item_id: id(task)?,
        }),
        ["projects", project, "tasks", task, "subtasks", subtask] => Subject::Task(WorkScope {
            parent: WorkParent::Task {
                project_id: id(project)?,
                task_id: id(task)?,
            },
            item_id: id(subtask)?,
        }),
        _ => return Err(missing()),
    })
}

fn read<T: DeserializeOwned>(body: &str) -> Result<T, Fault> {
    // The error can quote the question, so it is not passed on.
    serde_json::from_str(body)
        .map_err(|_| DomainError::validation("The assistant request is invalid.").into())
}

impl<S: Server> Engine<S> {
    /// Turns a chat about a goal, project, task or view into the request that carries the summary
    /// of it. The app sends that one itself, because its answer is a stream.
    pub async fn chat(&self, call: &Call) -> Result<Call, Reply> {
        match self.with_context(call).await {
            Ok(call) => Ok(call),
            Err(fault) => Err(fault.into_reply().await),
        }
    }

    async fn with_context(&self, call: &Call) -> Result<Call, Fault> {
        let Payload::Json(body) = &call.payload else {
            return Err(missing());
        };
        let subject = read_path(&call.path)?;
        let (turn, confirmed) = match subject {
            Subject::Project(_) => {
                let input: ProviderProjectChatRequest = read(body)?;
                (input.turn, input.send_project_data)
            }
            Subject::Goal(_) => {
                let input: ProviderGoalChatRequest = read(body)?;
                (input.turn, input.send_goal_data)
            }
            Subject::Task(_) => {
                let input: ProviderTaskChatRequest = read(body)?;
                (input.turn, input.send_task_data)
            }
            Subject::View { .. } => {
                let input: ProviderViewChatRequest = read(body)?;
                (input.turn, input.send_view_data)
            }
        };
        if !confirmed {
            return Err(DomainError::validation("Confirm sharing the summary.").into());
        }
        let context = match context(&self.services, self.account(), subject).await {
            Ok(context) => context,
            Err(error) => return Err(Fault::Refused(Reply::read(error.into_response()).await)),
        };
        let request = ProviderContextChatRequest {
            turn,
            send_context: true,
            context,
        };
        Ok(Call {
            method: "POST".to_owned(),
            path: "/api/v1/ai/context/chat".to_owned(),
            headers: Vec::new(),
            payload: Payload::Json(serde_json::to_string(&request)?),
        })
    }
}
