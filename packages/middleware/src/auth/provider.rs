//! Application identity and errors at the rsauth boundary.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use axum::http::request::Parts;
use milestones_core::{DomainError, DomainResult};
pub use rsauth::HttpError as AuthRejection;
use rsauth::{AuthError, AuthService, AuthUser, Principal, RsAuth, Scope, UserId, bearer};
use uuid::Uuid;

use crate::auth::{Caller, Directory, Person};
use crate::error_handler::HttpError;

/// The account loaded by the guard for this request.
pub(super) async fn caller(parts: &mut Parts) -> Result<Caller, HttpError> {
    let user = AuthUser::from_request_parts(parts, &())
        .await
        .map_err(HttpError::Auth)?;
    Ok(Caller {
        user_id: user.user_id.as_uuid(),
    })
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

#[async_trait]
impl Directory for AuthService {
    async fn find(&self, handle: &str) -> Result<Option<Uuid>, HttpError> {
        let account = self.find_user(handle).await?;
        Ok(account.map(|user| user.id.as_uuid()))
    }

    async fn known(&self, accounts: &[Uuid]) -> Result<BTreeMap<Uuid, Person>, HttpError> {
        let ids: Vec<UserId> = accounts.iter().copied().map(UserId::from).collect();
        let users = self.users(&ids).await?;
        Ok(users
            .into_iter()
            .map(|user| {
                let person = Person {
                    name: user.display_name.as_str().to_owned(),
                    username: user.username.as_str().to_owned(),
                };
                (user.id.as_uuid(), person)
            })
            .collect())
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
        self.verify().await.is_ok()
    }

    fn bearer(&self) -> Result<&str, AuthError> {
        self.authorization
            .to_str()
            .ok()
            .and_then(bearer)
            .ok_or(AuthError::Unauthorized)
    }

    async fn verify(&self) -> Result<Principal, AuthError> {
        let user = self.service.verify(self.bearer()?).await?;
        if user.user_id.as_uuid() != self.caller.user_id {
            return Err(AuthError::Unauthorized);
        }
        Ok(user)
    }

    pub async fn verify_session(&self, owner: Uuid) -> Result<(), HttpError> {
        let user = self.verify().await?;
        if user.user_id.as_uuid() != owner || user.session_id.is_none() {
            return Err(AuthError::Unauthorized.into());
        }
        Ok(())
    }

    /// Personal access tokens use the scoped verifier, just as in the HTTP guard.
    pub async fn verify_token(&self, caller: TokenCaller) -> Result<(), HttpError> {
        let tokens = self
            .service
            .access_tokens()
            .ok_or(AuthError::Unauthorized)?;
        let user = tokens.verify(self.bearer()?, Scope::Read).await?;
        if user.user_id.as_uuid() != self.caller.user_id
            || caller.user_id != self.caller.user_id
            || user.access.as_ref().map(|access| access.token_id.as_uuid()) != Some(caller.token_id)
        {
            return Err(AuthError::Unauthorized.into());
        }
        if caller.writable {
            user.require_scope(Scope::Write)?;
        }
        Ok(())
    }

    /// Recheck expiry and account state before acquiring a write connection. Only the
    /// documented session ID and username cross the storage boundary.
    pub async fn write_identity(&self) -> DomainResult<(Uuid, String)> {
        let user = self.verify().await.map_err(|error| {
            if error.status() >= 500 {
                DomainError::internal("middleware.session.verify.failed", error)
            } else {
                DomainError::new("Sign in again.", "UNAUTHORIZED")
            }
        })?;
        let session = user
            .session_id
            .ok_or_else(|| DomainError::new("Sign in again.", "UNAUTHORIZED"))?;
        Ok((session.as_uuid(), user.username.as_str().to_owned()))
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
