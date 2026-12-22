//! Application identity and errors at the rsauth boundary.

pub mod browser;
pub mod connect;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use axum::http::request::Parts;
pub use rsauth::HttpError as AuthRejection;
use rsauth::{AuthError, AuthService, AuthUser, RsAuth, Scope, UserId, bearer};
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

pub struct Person {
    pub name: String,
    pub username: String,
}

/// Finds the other people of a shared goal or project.
#[derive(Clone)]
pub struct People(Arc<AuthService>);

impl People {
    pub fn new(auth: &RsAuth) -> Self {
        Self(Arc::clone(auth.service()))
    }

    /// The active account with this username or verified email address.
    pub async fn find(&self, handle: &str) -> Result<Option<Uuid>, HttpError> {
        let account = self.0.find_user(handle).await?;
        Ok(account
            .filter(|user| !user.is_disabled() && !user.is_pending())
            .map(|user| user.id.as_uuid()))
    }

    /// Display names of accounts the caller may already see. A deleted account has none.
    pub async fn names(
        &self,
        accounts: impl IntoIterator<Item = Uuid>,
    ) -> Result<BTreeMap<Uuid, String>, HttpError> {
        let people = self.known(accounts).await?;
        Ok(people
            .into_iter()
            .map(|(id, person)| (id, person.name))
            .collect())
    }

    /// Accounts the caller may already see, without the deleted ones.
    pub async fn known(
        &self,
        accounts: impl IntoIterator<Item = Uuid>,
    ) -> Result<BTreeMap<Uuid, Person>, HttpError> {
        let mut ids: Vec<Uuid> = accounts.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let ids: Vec<UserId> = ids.into_iter().map(UserId::from).collect();
        let users = self.0.users(&ids).await?;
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
