use jiff::{ToSpan, tz::Offset};
use milestones_core::OpenTaskFilter;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{CallError, CallResult, Toolbox, args, parse};

const SCHEME: &str = "milestones://";

/// The fixed entries that MCP clients receive from `resources/list`.
pub fn resources() -> Value {
    json!([
        {"uri": "milestones://projects", "name": "projects", "title": "Projects", "mimeType": "application/json"},
        {"uri": "milestones://open-tasks", "name": "open-tasks", "title": "Open tasks", "mimeType": "application/json"},
        {"uri": "milestones://this-week", "name": "this-week", "title": "Open tasks due today and the next six days (UTC)", "mimeType": "application/json"},
        {"uri": "milestones://overdue", "name": "overdue", "title": "Open tasks due before today (UTC)", "mimeType": "application/json"},
        {"uri": "milestones://blocked", "name": "blocked", "title": "Open tasks with an unfinished dependency in an accessible project", "mimeType": "application/json"},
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
            None => self.open_task_resource(path).await,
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

    async fn open_task_resource(&self, path: &str) -> CallResult {
        let (name, offset) = match path.split_once("?offset=") {
            Some((name, value)) if value.bytes().all(|c| c.is_ascii_digit()) => {
                let offset = value.parse().map_err(|_| CallError::UnknownResource)?;
                (name, Some(offset))
            }
            _ => (path, None),
        };
        let today = Offset::UTC.to_datetime(self.now).date();
        let filter = match name {
            "open-tasks" => OpenTaskFilter::All,
            "this-week" => OpenTaskFilter::Due {
                from: Some(today),
                before: today.saturating_add(7.days()),
            },
            "overdue" => OpenTaskFilter::Due {
                from: None,
                before: today,
            },
            "blocked" => OpenTaskFilter::Blocked,
            _ => return Err(CallError::UnknownResource),
        };
        self.open_tasks(
            args::Paged {
                limit: None,
                offset,
            },
            filter,
        )
        .await
    }
}

fn record(id: &str) -> Result<Uuid, CallError> {
    id.parse().map_err(|_| CallError::UnknownResource)
}
