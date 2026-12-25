use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum NotificationKindDto {
    /// Someone assigned the caller.
    Assigned,
    /// Someone wrote the caller's `@username`.
    Mentioned,
    /// Someone commented on a task the caller is assigned to.
    Commented,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub kind: NotificationKindDto,
    /// Who did it. Null when the account was deleted.
    #[schema(required)]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub actor_username: Option<String>,
    /// Only on a device with a confirmed label for this person's sharing key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub saved_name: Option<String>,
    #[schema(format = "uuid")]
    pub project_id: String,
    pub project_title: String,
    /// The task or subtask.
    #[schema(format = "uuid")]
    pub task_id: String,
    pub task_title: String,
    pub read: bool,
    #[schema(format = DateTime)]
    pub created_at: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarkNotificationRequest {
    pub read: bool,
}

/// What the caller is told from now on.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationSettingsDto {
    pub assigned: bool,
    pub mentioned: bool,
    pub commented: bool,
    /// IDs of projects the caller hears nothing from.
    #[schema(max_items = 1000)]
    pub muted_projects: Vec<String>,
}
