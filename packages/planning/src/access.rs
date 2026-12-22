//! Who may use the goal or project in a path. A handler that takes a `Caller` serves the caller's
//! own records only; one that takes `CanView` or `CanEdit` also serves people it is shared with.

use axum::extract::{FromRef, FromRequestParts};
use axum::http::request::Parts;
use jiff::Timestamp;
use milestones_core::{Access, DomainError, Edit, Role};
use milestones_middleware::{Caller, HttpError};
use uuid::Uuid;

use crate::Planning;
use crate::input::{IfMatch, shared_target};

/// The caller owns the path's goal or project, or is a member of it.
pub struct CanView(pub Access);

/// The caller owns the path's goal or project, or is an editor of it.
pub struct CanEdit(pub Access);

/// Like `CanView`, and without access the caller's own records are searched: an owner keeps the
/// history of what they deleted.
pub struct CanViewHistory(pub Access);

impl<S> FromRequestParts<S> for CanView
where
    Planning: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        resolve(parts, &Planning::from_ref(state), Role::Viewer)
            .await
            .map(Self)
    }
}

impl<S> FromRequestParts<S> for CanEdit
where
    Planning: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        resolve(parts, &Planning::from_ref(state), Role::Editor)
            .await
            .map(Self)
    }
}

impl<S> FromRequestParts<S> for CanViewHistory
where
    Planning: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let caller = Caller::from_request_parts(parts, state).await?;
        let target = shared_target(parts, state).await?;
        let sharing = Planning::from_ref(state).sharing;
        match sharing.access(caller.user_id, target, Role::Viewer).await {
            Ok(access) => Ok(Self(access)),
            Err(DomainError::EntityNotFound { .. }) => Ok(Self(Access {
                owner: caller.user_id,
                actor: caller.user_id,
                role: Role::Owner,
            })),
            Err(error) => Err(error.into()),
        }
    }
}

async fn resolve(parts: &mut Parts, state: &Planning, needed: Role) -> Result<Access, HttpError> {
    let caller = Caller::from_request_parts(parts, state).await?;
    let target = shared_target(parts, state).await?;
    Ok(state.sharing.access(caller.user_id, target, needed).await?)
}

impl IfMatch {
    /// An edit in the owner's records, made by the caller.
    pub fn edit_in(&self, access: Access, id: Uuid) -> Edit {
        Edit {
            owner: access.owner,
            actor: access.actor,
            id,
            expected_revision: self.revision(),
            at: Timestamp::now(),
        }
    }
}
