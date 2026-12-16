//! Port for verifying inbound auth tokens.
//!
//! This template ships without an authentication provider. A project that needs sign-in, sessions,
//! or roles uses rsauth instead of this port (`docs/adr/005-authentication-with-rsauth.md`): its
//! router and guard replace the `auth` middleware. The port stays for projects without auth or
//! behind a gateway that already checks tokens.

use async_trait::async_trait;

use crate::shared::errors::DomainResult;

/// The caller a verified token belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Principal {
    pub user_id: String,
}

#[async_trait]
pub trait TokenVerifier: Send + Sync {
    /// Verifies the raw `Authorization` header value, when present.
    async fn verify(&self, header: Option<&str>) -> DomainResult<Principal>;
}
