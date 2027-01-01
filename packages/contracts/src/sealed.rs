//! Encrypted account contracts (ADR-006). The client crate seals and opens the records.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{RoleDto, SharedKindDto};

/// Whether the account is encrypted, which the web app asks before it loads anything else.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncryptionDto {
    /// Whether this server offers encryption.
    pub available: bool,
    pub encrypted: bool,
}

/// An account that shares a space.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonDto {
    pub id: Uuid,
    /// The display name, or what the owner typed while the invitation is open.
    pub name: String,
    /// Null while the invitation is open.
    pub username: Option<String>,
}

/// Someone in a space besides its owner.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceMemberDto {
    pub person: PersonDto,
    pub role: RoleDto,
    /// False for an open invitation, which only the owner sees.
    pub joined: bool,
    /// In the shared goal of this project.
    pub inherited: bool,
}

/// The goal or project that a space shares.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceTargetDto {
    pub kind: SharedKindDto,
    pub id: Uuid,
    /// The shared goal of a project. Everyone in the goal is in the project too.
    pub goal_id: Option<Uuid>,
}

/// Everything that one key opens.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceDto {
    /// The account for its own space, otherwise the RSAuth group that has the key.
    pub id: Uuid,
    pub owner: PersonDto,
    /// Null for the account's own space.
    pub target: Option<SpaceTargetDto>,
    pub role: RoleDto,
    /// A restore starts a new history at the position of the backup.
    pub history: Uuid,
    pub previous_history: Option<Uuid>,
    pub restore_seq: i64,
    /// The position of the newest change.
    pub seq: i64,
    pub members: Vec<SpaceMemberDto>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSpaceRequest {
    /// History of the owner's private space when deciding what to share.
    pub account_history: Uuid,
    pub target: SpaceTargetDto,
}

/// A newly shared space can receive records before the next list of spaces.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedSpaceDto {
    pub history: Uuid,
}

/// A space the account may join.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceInvitationDto {
    pub space_id: Uuid,
    pub target: SpaceTargetDto,
    pub owner: PersonDto,
    pub role: RoleDto,
    /// Only the title, when available. The recipient can decline without opening it.
    pub title: Option<EnvelopeDto>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpacesDto {
    pub spaces: Vec<SpaceDto>,
}

/// Ciphertext in base64url and the ID of the key that opens it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvelopeDto {
    pub kid: String,
    pub sealed: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedRecordDto {
    /// The device records which space history this position came from when caching a page.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "Option<String>", optional))]
    pub cached_history: Option<Uuid>,
    pub kind: String,
    #[cfg_attr(test, ts(as = "String"))]
    pub id: Uuid,
    /// Counts up from 1 and is part of what the content is sealed with.
    pub version: i64,
    pub seq: i64,
    pub content: EnvelopeDto,
    /// A device removed the record from the space. The content is sealed JSON null, as proof.
    pub removed: bool,
    /// The file of an attachment.
    #[cfg_attr(test, ts(as = "Option<String>"))]
    pub file_id: Option<Uuid>,
}

/// Where a device left off in each space.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadRecordsRequest {
    /// 1 to 1000 distinct spaces.
    pub spaces: Vec<RecordPositionDto>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordPositionDto {
    #[cfg_attr(test, ts(as = "String"))]
    pub id: Uuid,
    /// The position of the last record the device has, or 0.
    pub after: i64,
}

/// The next records of one space, in order of position.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpaceRecordsDto {
    #[cfg_attr(test, ts(as = "String"))]
    pub space_id: Uuid,
    pub records: Vec<SealedRecordDto>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedChangeDto {
    pub space_id: Uuid,
    /// Last observed position of a shared space when writing records that depend on a task or moving work out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_seq: Option<i64>,
    /// The history on which this device made the edit.
    pub history: Uuid,
    pub kind: String,
    pub id: Uuid,
    /// One more than the version it replaces.
    pub version: i64,
    pub content: EnvelopeDto,
    /// Removes the record from the space. The content is then JSON null, sealed under its next version.
    #[serde(default)]
    pub removed: bool,
    pub file_id: Option<Uuid>,
}

/// A confirmed device archive import. Large edits use the same endpoint without a marker.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveOperationDto {
    Merge,
    Replace,
}

/// Changes in any spaces, saved together or not at all. The ordinary changes route takes up to
/// 1000 records. Larger edits and backups use the restore route.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSealedRequest {
    pub changes: Vec<SealedChangeDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<ArchiveOperationDto>,
    /// Only accepted by the whole-account restore endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer: Option<BackupTransferDto>,
    /// State observed during confirmation of a complete replacement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<BackupReplacementDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sharing: Option<SharingChangeDto>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharingChangeDto {
    pub account_history: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Object)]
    pub groups: Option<Value>,
    #[serde(default)]
    pub spaces: Vec<PlacedSpaceDto>,
    #[serde(default)]
    pub ended: Vec<SpacePositionDto>,
    #[serde(default)]
    pub invited: Vec<NewMemberDto>,
    #[serde(default)]
    pub removed: Vec<SpacePersonDto>,
}

impl std::fmt::Debug for SharingChangeDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharingChangeDto")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlacedSpaceDto {
    pub target: SpaceTargetDto,
    pub history: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpacePositionDto {
    pub id: Uuid,
    pub history: Uuid,
    pub seq: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewMemberDto {
    pub space_id: Uuid,
    pub account_id: Uuid,
    pub role: RoleDto,
    pub invited_as: String,
    pub title: Option<EnvelopeDto>,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpacePersonDto {
    pub space_id: Uuid,
    pub account_id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedRecordsDto {
    pub spaces: Vec<SpacePositionDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<SavedGroupsDto>,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedGroupsDto {
    pub history: String,
    pub position: i64,
    pub revision: Option<i64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupPositionDto {
    pub id: Uuid,
    pub history: Uuid,
    pub seq: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupReplacementDto {
    pub key_id: String,
    /// Includes sharing changes that do not alter the record position.
    pub owned_revision: i64,
    pub spaces: Vec<BackupPositionDto>,
}

/// IDs from one validated archive, used for a cross-account merge preview.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupCollisionRequest {
    pub ids: Vec<Uuid>,
}

/// Conditions that must still hold when an explicitly confirmed merge commits.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupTransferDto {
    /// Archive IDs that were reassigned because another account had reserved them.
    pub sources: Vec<Uuid>,
    /// The archive's final IDs, including the records that kept their original identities.
    pub destinations: Vec<Uuid>,
}

/// Whom an invitation would go to.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FindPersonRequest {
    /// A username or a verified email address.
    pub account: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InviteToSpaceRequest {
    pub account_id: Uuid,
    /// Editor or viewer.
    pub role: RoleDto,
    /// What the owner typed.
    pub invited_as: String,
    /// Separately sealed title, at most 960 base64url bytes.
    pub title: Option<EnvelopeDto>,
}

/// Authors of comments and changes who are not in the goal or project any more.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NamesRequest {
    /// At most 1000.
    pub accounts: Vec<Uuid>,
}

/// The ID of an account or of an uploaded file.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdDto {
    pub id: Uuid,
}

/// A record in the form that devices use.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlainRecordDto {
    pub kind: String,
    pub id: Uuid,
    #[schema(value_type = Object)]
    pub content: Value,
}

/// Everything an account has in plaintext.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlainRecordsDto {
    pub fingerprint: String,
    pub records: Vec<PlainRecordDto>,
}

/// One record of [`PlainRecordsDto`], sealed as version 1 for the account's own space.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstSealedDto {
    pub kind: String,
    pub id: Uuid,
    pub content: EnvelopeDto,
    pub file_id: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnableEncryptionRequest {
    /// Of the plaintext that was sealed.
    pub fingerprint: String,
    pub records: Vec<FirstSealedDto>,
}

#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DisableEncryptionRequest {
    pub history: Uuid,
    /// The position of the account's own space that `records` has.
    pub seq: i64,
    pub records: Vec<PlainRecordDto>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::sealed::SharingChangeDto;

    #[test]
    fn sharing_changes_hide_the_proof() {
        let input: SharingChangeDto = serde_json::from_value(json!({
            "accountHistory": "a8e38cb9-e9a6-42b6-a19f-dc021d9aef98",
            "groups": {
                "proof": "test-vault-proof",
                "groups": [{"grants": [{"sealed": "test-group-grant"}]}]
            }
        }))
        .unwrap();
        let debug = format!("{input:?}");
        assert!(!debug.contains("test-vault-proof"));
        assert!(!debug.contains("test-group-grant"));
    }
}
