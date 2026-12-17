use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum AuditEventDto {
    #[serde(rename = "backup.export.requested")]
    ExportRequested,
    #[serde(rename = "backup.export")]
    Export,
    #[serde(rename = "backup.restore")]
    Restore,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum AuditOutcomeDto {
    Accepted,
    Succeeded,
    Failed,
}

/// A security audit entry. The optional peer address records the transport peer at request
/// time, which may be a direct proxy.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuditEntryDto {
    #[schema(format = DateTime)]
    pub occurred_at: String,
    #[schema(format = "uuid")]
    pub actor_id: String,
    pub event_type: AuditEventDto,
    pub outcome: AuditOutcomeDto,
    #[schema(required)]
    pub peer_address: Option<String>,
}
