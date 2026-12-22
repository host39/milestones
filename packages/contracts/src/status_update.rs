use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::SharedKindDto;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum UpdateStateDto {
    OnTrack,
    AtRisk,
    OffTrack,
    Complete,
}

/// What someone said about how a goal or project is going.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatusUpdateDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub kind: SharedKindDto,
    /// The goal or project.
    #[schema(format = "uuid")]
    pub item_id: String,
    #[schema(format = "uuid")]
    pub author_id: String,
    /// Null when the account was deleted.
    #[schema(required)]
    pub author_name: Option<String>,
    pub state: UpdateStateDto,
    /// Markdown.
    pub note: String,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[schema(required, format = Date)]
    pub target: Option<String>,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(required, format = DateTime)]
    pub edited_at: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveStatusUpdateRequest {
    pub state: UpdateStateDto,
    #[schema(max_length = 2000)]
    pub note: String,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[schema(required, format = Date)]
    pub target: Option<String>,
}
