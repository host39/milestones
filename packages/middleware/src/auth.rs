//! Application identity and errors at the rsauth boundary.

pub mod browser;
pub mod connect;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use axum::http::request::Parts;
use milestones_core::{DomainError, DomainResult};
pub use rsauth::HttpError as AuthRejection;
use rsauth::{AuthError, AuthService, AuthUser, RsAuth, Scope, User, UserId, bearer};
use uuid::Uuid;

use crate::error_handler::HttpError;

/// The account loaded by the guard for this request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Caller {
    pub user_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state)
            .await
            .map_err(HttpError::Auth)?;
        Ok(Self {
            user_id: user.user_id.as_uuid(),
        })
    }
}

/// A caller that presented a personal access token.
#[derive(Clone, Copy, Debug)]
pub struct TokenCaller {
    pub user_id: Uuid,
    pub token_id: Uuid,
    pub writable: bool,
}

impl<S: Send + Sync> FromRequestParts<S> for TokenCaller {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state)
            .await
            .map_err(HttpError::Auth)?;
        let principal = user.principal();
        let access = principal.access.as_ref().ok_or(AuthError::Unauthorized)?;
        Ok(Self {
            user_id: principal.user_id.as_uuid(),
            token_id: access.token_id.as_uuid(),
            writable: principal.has_scope(Scope::Write),
        })
    }
}

/// Resolve an already selected account ID, without exposing account details.
#[derive(Clone)]
pub struct ShareRecipients(Arc<AuthService>);

impl ShareRecipients {
    pub fn new(auth: &RsAuth) -> Self {
        Self(Arc::clone(auth.service()))
    }

    pub async fn require_active(&self, id: Uuid) -> DomainResult<()> {
        let account = self
            .0
            .user(UserId::from(id))
            .await
            .map_err(|error| DomainError::internal("auth.share.recipient.failed", error))?;
        if !account.is_some_and(|user| !user.is_disabled() && !user.is_pending()) {
            return Err(DomainError::not_found("Account", id.to_string()));
        }
        Ok(())
    }

    /// Resolve the caller or authors from an already authorized comment page.
    pub async fn comment_author_names(
        &self,
        authors: &[Uuid],
    ) -> DomainResult<BTreeMap<Uuid, String>> {
        let users = self.known_users(authors).await?;
        Ok(users
            .into_iter()
            .map(|user| (user.id.as_uuid(), user.display_name.as_str().to_owned()))
            .collect())
    }

    /// Resolve people identified by the caller's authorized member or assignment data.
    pub async fn active_member_names(
        &self,
        members: &[Uuid],
    ) -> DomainResult<BTreeMap<Uuid, String>> {
        Ok(self
            .known_users(members)
            .await?
            .into_iter()
            .filter(|user| !user.is_disabled() && !user.is_pending())
            .map(|user| (user.id.as_uuid(), user.display_name.as_str().to_owned()))
            .collect())
    }

    async fn known_users(&self, ids: &[Uuid]) -> DomainResult<Vec<User>> {
        let ids = ids.iter().copied().map(UserId::from).collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.0
            .users(&ids)
            .await
            .map_err(|error| DomainError::internal("auth.project.accounts.failed", error))
    }
}

/// Recheck streams with the same provider as the request guard. Browser
/// requests have already passed through the same-origin cookie adapter.
#[derive(Clone)]
pub struct StreamVerifier(Arc<AuthService>);

pub struct StreamSession {
    service: Arc<AuthService>,
    authorization: HeaderValue,
    caller: Caller,
}

impl StreamVerifier {
    pub fn new(auth: &RsAuth) -> Self {
        Self(Arc::clone(auth.service()))
    }

    pub fn session(
        &self,
        caller: Caller,
        mut headers: HeaderMap,
    ) -> Result<StreamSession, HttpError> {
        let mut authorization = headers
            .remove(AUTHORIZATION)
            .ok_or(AuthError::Unauthorized)?;
        authorization.set_sensitive(true);
        Ok(StreamSession {
            service: Arc::clone(&self.0),
            authorization,
            caller,
        })
    }
}

impl StreamSession {
    pub async fn valid(&self) -> bool {
        let Some(token) = self.authorization.to_str().ok().and_then(bearer) else {
            return false;
        };
        self.service
            .verify(token)
            .await
            .is_ok_and(|user| user.user_id.as_uuid() == self.caller.user_id)
    }
}

impl From<AuthError> for HttpError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error.into())
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use axum::http::header::{RETRY_AFTER, WWW_AUTHENTICATE};
    use axum::response::IntoResponse;

    use super::*;

    #[test]
    fn preserves_provider_rejection_headers() {
        let unauthorized = HttpError::from(AuthError::Unauthorized).into_response();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(unauthorized.headers()[WWW_AUTHENTICATE], "Bearer");

        let limited = HttpError::from(AuthError::RateLimited {
            retry_after_secs: 12,
        })
        .into_response();
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()[RETRY_AFTER], "12");
    }
}
