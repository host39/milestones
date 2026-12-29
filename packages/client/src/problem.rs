use milestones_contracts::sealed::{PersonDto, SpaceDto, SpaceTargetDto};
use rsauth::vault::VaultError;
use uuid::Uuid;

/// Something that the person should know or decide about.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// `UNREADABLE`: records that do not open. `CLOSED`: a shared goal or project whose key cannot
    /// be trusted. `SHARE_UNAVAILABLE`: a guest space waiting for another read.
    /// `CONTACT_UNAVAILABLE`: the owner needs to retry a member's key lookup.
    /// `KEY_NEW`, `KEY_CHANGED` and `KEY_MISSING`: an account that waits for the shared
    /// key until its own key is accepted, or until it turns on encryption. `MEMBER_NEW`: the server
    /// says that an account is in something, and no device of the owner let it in. `MEMBER_LEFT`: an
    /// account that left and gets the key again once its own device asks for it. `UNFINISHED`: a
    /// change of who can read something, which the next synchronization repeats.
    /// `ASSIGNMENTS_PENDING`: departed people still listed on tasks. `WENT_BACK`: the
    /// server served older records than before or an unverified removal.
    pub code: &'static str,
    pub target: Option<SpaceTargetDto>,
    pub account: Option<Uuid>,
    /// The name of the account.
    pub name: Option<String>,
    /// The title of the goal or project that somebody wants to be in.
    pub title: Option<String>,
    pub count: usize,
}

impl Problem {
    pub(crate) fn unreadable(space: &SpaceDto, count: usize) -> Self {
        Self {
            code: "UNREADABLE",
            target: space.target,
            account: None,
            name: None,
            title: None,
            count,
        }
    }

    pub(crate) fn unavailable(space: &SpaceDto) -> Self {
        Self {
            target: space.target,
            account: Some(space.owner.id),
            name: Some(space.owner.name.clone()),
            ..Self::plain("SHARE_UNAVAILABLE")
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
            title: None,
            count: 1,
        }
    }

    pub(crate) fn person(code: &'static str, target: SpaceTargetDto, person: &PersonDto) -> Self {
        Self {
            code,
            target: Some(target),
            account: Some(person.id),
            name: Some(person.name.clone()),
            title: None,
            count: 1,
        }
    }

    pub(crate) fn unfinished() -> Self {
        Self::plain("UNFINISHED")
    }

    pub(crate) fn assignments(target: SpaceTargetDto, title: Option<String>, count: usize) -> Self {
        Self {
            target: Some(target),
            title,
            count,
            ..Self::plain("ASSIGNMENTS_PENDING")
        }
    }

    pub(crate) fn went_back(private_copy: Option<Uuid>) -> Self {
        Self {
            account: private_copy,
            ..Self::plain("WENT_BACK")
        }
    }

    pub(crate) fn tasks(code: &'static str, count: usize) -> Option<Self> {
        (count > 0).then(|| Self {
            count,
            ..Self::plain(code)
        })
    }

    pub(crate) fn missing_file(name: String) -> Self {
        Self {
            title: Some(name),
            ..Self::plain("FILE_MISSING")
        }
    }

    fn plain(code: &'static str) -> Self {
        Self {
            code,
            target: None,
            account: None,
            name: None,
            title: None,
            count: 1,
        }
    }
}
