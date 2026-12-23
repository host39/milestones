use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What the account lets AI clients reach over MCP.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpSettingsDto {
    pub enabled: bool,
    /// Offer the tools that delete records or change many at once.
    pub allow_destructive: bool,
    /// Null selects every project, including later ones.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required, min_items = 1, max_items = 100)]
    pub project_ids: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum McpOutcomeDto {
    /// The result was never recorded.
    Started,
    Succeeded,
    Failed,
}

/// What taking back a change did.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpUndoDto {
    /// Parts that stayed, because their records changed since.
    #[cfg_attr(test, ts(type = "number"))]
    pub skipped: usize,
}

/// A change that an AI client made or tried to make.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpActionDto {
    #[schema(format = "uuid")]
    pub id: String,
    /// The access token that the client used.
    #[schema(format = "uuid")]
    pub token_id: String,
    #[schema(required, format = "uuid")]
    pub record_id: Option<String>,
    pub tool: String,
    pub outcome: McpOutcomeDto,
    #[schema(format = DateTime)]
    pub occurred_at: String,
    /// Whether the change can still be taken back. That fails when the record changed since.
    pub can_undo: bool,
    #[schema(required, format = DateTime)]
    pub undone_at: Option<String>,
}
