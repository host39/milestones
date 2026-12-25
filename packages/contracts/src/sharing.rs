//! Goals and projects shared between accounts, and who works on what.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{GoalDto, ProjectDto};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum RoleDto {
    Viewer,
    Editor,
    Owner,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum SharedKindDto {
    Goal,
    Project,
}

/// Someone in a goal or project.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberDto {
    /// The account ID.
    #[schema(format = "uuid")]
    pub id: String,
    /// The display name, or what the owner typed while the invitation is open.
    pub name: String,
    /// For `assignee:` filters. Null while the invitation is open.
    pub username: Option<String>,
    /// Only on a device with a confirmed label for this sharing key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub saved_name: Option<String>,
    pub role: RoleDto,
    /// False for an open invitation, which only the owner sees.
    pub joined: bool,
    /// In this project through its goal, where the owner changes it.
    pub inherited: bool,
    /// Whether this is the caller.
    pub you: bool,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InviteMemberRequest {
    /// A username or a verified email address.
    pub account: String,
    /// Editor or viewer.
    pub role: RoleDto,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberRoleRequest {
    /// Editor or viewer.
    pub role: RoleDto,
}

/// A goal or project the caller may join.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvitationDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub kind: SharedKindDto,
    pub title: String,
    /// The display name of the owner.
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub owner_username: Option<String>,
    /// Only on a device with a confirmed label for the owner's sharing key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub saved_name: Option<String>,
    pub role: RoleDto,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedGoalDto {
    pub goal: GoalDto,
    /// The display name of the owner.
    pub owner: String,
    pub role: RoleDto,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedProjectDto {
    pub project: ProjectDto,
    /// The display name of the owner.
    pub owner: String,
    pub role: RoleDto,
}

/// Membership that remains available when the record cannot be displayed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnavailableShareDto {
    pub kind: SharedKindDto,
    #[schema(format = "uuid")]
    pub id: String,
    pub owner: String,
    pub role: RoleDto,
}

/// Everything others share with the caller.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedDto {
    pub goals: Vec<SharedGoalDto>,
    /// Archived projects included.
    pub projects: Vec<SharedProjectDto>,
    pub unavailable: Vec<UnavailableShareDto>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetAssigneesRequest {
    /// Everyone who works on it, replacing the previous people. Empty for nobody.
    #[schema(max_items = 10)]
    pub account_ids: Vec<String>,
}
