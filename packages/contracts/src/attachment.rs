use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(required, format = "uuid")]
    pub goal_id: Option<String>,
    #[schema(required, format = "uuid")]
    pub project_id: Option<String>,
    #[schema(required, format = "uuid")]
    pub task_id: Option<String>,
    #[schema(required, format = "uuid")]
    pub subtask_id: Option<String>,
    #[schema(min_length = 1)]
    pub file_name: String,
    // Declared by the sender. Downloads always use application/octet-stream.
    pub media_type: String,
    #[schema(minimum = 0)]
    pub byte_size: u64,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(format = DateTime)]
    pub updated_at: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PatchAttachmentRequest {
    // Display name only, up to 255 UTF-8 bytes.
    #[schema(min_length = 1, max_length = 255)]
    pub file_name: String,
}

/// A single multipart file with an explicit UTF-8 display name.
#[derive(ToSchema)]
#[schema(max_properties = 1)]
pub struct UploadAttachment {
    #[schema(format = Binary)]
    pub file: String,
}
