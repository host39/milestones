use milestones_contracts::sealed::{PersonDto, SpaceDto, SpaceTargetDto};
use rsauth::vault::VaultError;
use uuid::Uuid;

/// Something that the person should know or decide about.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// `UNREADABLE`: records that do not open. `CLOSED`: a shared goal or project whose key cannot
    /// be trusted. `KEY_NEW`, `KEY_CHANGED` and `KEY_MISSING`: an account that waits for the shared
    /// key until its own key is accepted, or until it turns on encryption. `UNFINISHED`: a change
    /// of who can read something, which the next synchronization repeats.
    pub code: &'static str,
    pub target: Option<SpaceTargetDto>,
    pub account: Option<Uuid>,
    /// The name of the account.
    pub name: Option<String>,
    pub count: usize,
}

impl Problem {
    pub(crate) fn unreadable(space: &SpaceDto, count: usize) -> Self {
        Self {
            code: "UNREADABLE",
            target: space.target,
            account: None,
            name: None,
            count,
        }
    }

    pub(crate) fn closed(
        target: Option<SpaceTargetDto>,
        owner: &PersonDto,
        error: &VaultError,
    ) -> Self {
        tracing::warn!(user_id = %owner.id, %error, "client.space.closed");
        let code = match error {
            VaultError::Untrusted(_) => "KEY_NEW",
            VaultError::KeyChanged(_) => "KEY_CHANGED",
            _ => "CLOSED",
        };
        Self {
            code,
            target,
            account: Some(owner.id),
            name: Some(owner.name.clone()),
            count: 1,
        }
    }

    pub(crate) fn person(code: &'static str, target: SpaceTargetDto, person: &PersonDto) -> Self {
        Self {
            code,
            target: Some(target),
            account: Some(person.id),
            name: Some(person.name.clone()),
            count: 1,
        }
    }

    pub(crate) fn unfinished() -> Self {
        Self {
            code: "UNFINISHED",
            target: None,
            account: None,
            name: None,
            count: 1,
        }
    }
}
