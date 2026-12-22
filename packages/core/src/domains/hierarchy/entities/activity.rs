use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActivityAction {
    Created,
    Updated,
    Deleted,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ActivitySource {
    Taskies,
}

impl ActivitySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Taskies => "taskies",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Activity {
    pub revision: i64,
    pub user_id: Uuid,
    pub source: Option<ActivitySource>,
    pub occurred_at: Timestamp,
    pub action: ActivityAction,
    pub changed_fields: Vec<&'static str>,
}
