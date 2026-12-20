use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDto {
    pub provider: String,
    pub model: String,
    pub destination: String,
}

/// Consent applies only to this prompt and the displayed provider settings.
///
/// The destination is the exact normalized provider base, including the API path.
/// Set `sendPrompt` to confirm sending the prompt to the provider for processing.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderChatRequest {
    #[schema(min_length = 1, max_length = 128)]
    pub model: String,
    #[schema(min_length = 1, max_length = 512)]
    pub destination: String,
    pub send_prompt: bool,
    #[schema(min_length = 1, max_length = 4096, write_only)]
    pub prompt: String,
}

/// A single turn with explicit permission to send bounded context for the path project.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderProjectChatRequest {
    pub turn: ProviderChatRequest,
    pub send_project_data: bool,
}

/// A single turn with explicit permission to send bounded context for the path goal.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderGoalChatRequest {
    pub turn: ProviderChatRequest,
    pub send_goal_data: bool,
}

/// A single turn with explicit permission to share the path task or subtask summary.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderTaskChatRequest {
    pub turn: ProviderChatRequest,
    pub send_task_data: bool,
}

/// A single turn with explicit permission to share the path view's saved metadata.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderViewChatRequest {
    pub turn: ProviderChatRequest,
    pub send_view_data: bool,
}

/// The project owner's preference for including this project in Assistant context.
#[derive(Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectAssistantPreference {
    pub excluded: bool,
}

/// Client-confirmed text only. Credentials and planning snapshots are never saved here.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveAssistantReply {
    pub id: String,
    #[schema(min_length = 1, max_length = 4096)]
    pub prompt: String,
    #[schema(min_length = 1, max_length = 16000)]
    pub reply: String,
}

#[derive(Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct AssistantReplyDto {
    pub id: String,
    pub created_at: String,
    pub prompt: String,
    pub reply: String,
}
