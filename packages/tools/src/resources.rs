use serde_json::{Value, json};
use uuid::Uuid;

use crate::{CallError, CallResult, Toolbox, args, parse};

const SCHEME: &str = "milestones://";

/// The fixed entries that MCP clients receive from `resources/list`.
pub fn resources() -> Value {
    json!([
        {"uri": "milestones://projects", "name": "projects", "title": "Projects", "mimeType": "application/json"},
        {"uri": "milestones://open-tasks", "name": "open-tasks", "title": "Open tasks", "mimeType": "application/json"},
    ])
}

pub fn resource_templates() -> Value {
    json!([
        {"uriTemplate": "milestones://projects/{projectId}", "name": "project", "title": "Project", "mimeType": "application/json"},
        {"uriTemplate": "milestones://goals/{goalId}", "name": "goal", "title": "Goal", "mimeType": "application/json"},
    ])
}

impl Toolbox<'_> {
    pub async fn read_resource(&self, uri: &str) -> CallResult {
        let path = uri.strip_prefix(SCHEME).ok_or(CallError::UnknownResource)?;
        match path.split_once('/') {
            None if path == "projects" => self.list_projects(parse(json!({}))?).await,
            None if path == "open-tasks" => self.list_open_tasks(parse(json!({}))?).await,
            Some(("projects", id)) => {
                self.get_project(args::ProjectRef {
                    project_id: record(id)?,
                })
                .await
            }
            Some(("goals", id)) => {
                self.get_goal(args::GoalRef {
                    goal_id: record(id)?,
                })
                .await
            }
            _ => Err(CallError::UnknownResource),
        }
    }
}

fn record(id: &str) -> Result<Uuid, CallError> {
    id.parse().map_err(|_| CallError::UnknownResource)
}
