use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportRequest {}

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
}
