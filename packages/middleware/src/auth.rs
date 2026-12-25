//! Who sent the request, and the names of the people they share with.

#[cfg(feature = "server")]
pub mod browser;
#[cfg(feature = "server")]
pub mod connect;
#[cfg(feature = "server")]
mod provider;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use milestones_core::domains::sharing::PersonNames;
use milestones_core::{DomainError, DomainResult};
use uuid::Uuid;

#[cfg(feature = "server")]
pub use crate::auth::provider::{AuthRejection, StreamSession, StreamVerifier, TokenCaller};
use crate::error_handler::HttpError;

/// The account this request acts for. The server's guard proves it. On an unlocked device it is
/// the account whose records the device decrypted, put into the request by the device itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Caller {
    pub user_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        if let Some(caller) = parts.extensions.get::<Self>() {
            return Ok(*caller);
        }
        #[cfg(feature = "server")]
        return provider::caller(parts).await;
        #[cfg(not(feature = "server"))]
        Err(HttpError::Status {
            status: axum::http::StatusCode::UNAUTHORIZED,
            message: "Unlock your data to continue.",
            code: "UNAUTHORIZED",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Person {
    pub name: String,
    pub username: String,
}

/// Where accounts are looked up: the sign-in provider, or what a device was told by it.
#[async_trait]
pub trait Directory: Send + Sync {
    /// The active account with this username or verified email address.
    async fn find(&self, handle: &str) -> Result<Option<Uuid>, HttpError>;

    /// Accounts by ID, without the deleted ones.
    async fn known(&self, accounts: &[Uuid]) -> Result<BTreeMap<Uuid, Person>, HttpError>;
}

/// Finds the other people of a shared goal or project.
#[derive(Clone)]
pub struct People(Arc<dyn Directory>);

impl People {
    pub fn new(directory: Arc<dyn Directory>) -> Self {
        Self(directory)
    }

    /// The active account with this username or verified email address.
    pub async fn find(&self, handle: &str) -> Result<Option<Uuid>, HttpError> {
        self.0.find(handle).await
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
        self.0.known(&ids).await
    }
}

#[async_trait]
impl PersonNames for People {
    async fn names(&self, accounts: &[Uuid]) -> DomainResult<BTreeMap<Uuid, String>> {
        self.names(accounts.iter().copied())
            .await
            .map_err(|error| match error {
                HttpError::Domain(error) => error,
                _ => DomainError::internal(
                    "middleware.people.names.failed",
                    "Account directory unavailable",
                ),
            })
    }
}
