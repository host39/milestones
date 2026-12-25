use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::fields::present;

/// Omit `project_ids` to export the whole account. File metadata and contents are included by default.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, min_items = 1, max_items = 100)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, default = true)]
    pub include_attachments: Option<bool>,
}

/// Used only for this download. A lost password cannot be recovered.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(deny_unknown_fields)]
pub struct BackupPasswordRequest {
    #[schema(min_length = 1, max_length = 1024, format = "password", write_only)]
    pub password: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum BackupStatusDto {
    Queued,
    Running,
    Ready,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub status: BackupStatusDto,
    #[schema(required, maximum = 1_073_741_824u32)]
    pub size_bytes: Option<u32>,
    #[schema(format = DateTime)]
    pub requested_at: String,
    #[schema(required, minimum = 1, maximum = 100)]
    pub selected_projects: Option<i32>,
    pub include_attachments: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub failure_reason: Option<String>,
}

/// Counts verified from the archive. Tasks exclude subtasks.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupPreviewDto {
    pub version: u32,
    #[schema(format = DateTime)]
    pub created_at: String,
    pub projects: u32,
    pub goals: u32,
    pub tasks: u32,
    pub subtasks: u32,
    pub attachments: u32,
    // Omitted records by kind with an example ID. A partial archive is merge-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    #[schema(nullable = false, min_items = 1, max_items = 14)]
    pub omissions: Option<Vec<String>>,
    // Available only when previewing a full account archive including files.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    #[schema(nullable = false, pattern = "^[a-f0-9]{64}$")]
    pub replacement_token: Option<String>,
    /// Available when a merge would have to rename IDs reserved outside this account.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    #[schema(nullable = false, pattern = "^[a-f0-9]{64}$")]
    pub transfer_token: Option<String>,
}

/// A binary age file and the passphrase for this upload only.
#[derive(ToSchema)]
#[schema(max_properties = 2)]
pub struct EncryptedBackupUpload {
    #[schema(format = Binary)]
    pub file: String,
    #[schema(min_length = 1, max_length = 1024, format = "password", write_only)]
    pub password: String,
}
