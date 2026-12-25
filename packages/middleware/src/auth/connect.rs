//! Connects another application to an account that is signed in to the web app.

use std::sync::Arc;

use axum::http::HeaderMap;
use axum::http::header::{AUTHORIZATION, ORIGIN};
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{
    AccessTokenId, AccessTokenService, AuthError, AuthResult, AuthService, NewAccessToken,
    Principal, RsAuth, Scope, SessionToken, bearer,
};
use uuid::Uuid;

use crate::WebOrigin;
use crate::auth::browser::{forward_cookie, from_same_origin};

/// Days that a connection lasts, unless the deployment allows fewer.
const LIFETIME_DAYS: i64 = 30;

#[derive(Clone)]
pub struct Connections {
    origin: WebOrigin,
    sessions: Arc<AuthService>,
    tokens: Arc<AccessTokenService>,
}

/// A person who is signed in to the web app in this browser.
#[derive(Clone)]
pub struct WebSession(Principal);

impl WebSession {
    pub fn user_id(&self) -> Uuid {
        self.0.user_id.as_uuid()
    }

    pub fn username(&self) -> &str {
        self.0.username.as_str()
    }

    pub fn principal(&self) -> &Principal {
        &self.0
    }
}

/// A personal access token made for a connection.
pub struct Connection {
    pub secret: SessionToken,
    pub writable: bool,
    pub expires_in_seconds: i64,
    pub expires_at: i64,
    id: AccessTokenId,
    owner: WebSession,
}

impl Connection {
    pub fn id(&self) -> Uuid {
        self.id.as_uuid()
    }
}

impl Connections {
    /// None while the deployment has personal access tokens turned off.
    pub fn new(origin: WebOrigin, auth: &RsAuth) -> Option<Self> {
        Some(Self {
            origin,
            sessions: Arc::clone(auth.service()),
            tokens: Arc::clone(auth.access_tokens()?),
        })
    }

    pub fn origin(&self) -> &str {
        self.origin.as_str()
    }

    /// Read the session cookie of a page request. The caller must not change anything for it
    /// before [`Self::submitted`] confirms the request.
    pub async fn session(&self, headers: &HeaderMap) -> AuthResult<WebSession> {
        let mut headers = headers.clone();
        headers.remove(AUTHORIZATION);
        forward_cookie(&mut headers)?;
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(bearer)
            .ok_or(AuthError::Unauthorized)?;
        self.sessions.verify(token).await.map(WebSession)
    }

    /// Whether a form was submitted by a page of the web origin.
    pub fn submitted(&self, headers: &HeaderMap) -> bool {
        from_same_origin(headers) && headers.get_all(ORIGIN).iter().eq([self.origin.value()])
    }

    pub async fn connect(
        &self,
        session: &WebSession,
        name: &str,
        writable: bool,
    ) -> AuthResult<Connection> {
        let mut scopes = vec![Scope::Read];
        if writable {
            scopes.push(Scope::Write);
        }
        let longest = self.sessions.config().access_token_max().as_hours() / 24;
        let days = LIFETIME_DAYS.min(longest);
        let input = NewAccessToken::new(name, scopes, u32::try_from(days).unwrap_or(1));
        let created = self.tokens.create(&session.0, input).await?;
        Ok(Connection {
            secret: created.token,
            writable,
            expires_in_seconds: days * 24 * 60 * 60,
            expires_at: created.access_token.expires_at.as_microsecond(),
            id: created.access_token.id,
            owner: session.clone(),
        })
    }

    pub async fn disconnect(&self, connection: &Connection) {
        let revoked = self.tokens.revoke(&connection.owner.0, connection.id);
        if let Err(error) = revoked.await {
            tracing::error!(error = %error, "auth.connection.revoke.failed");
        }
    }
}

/// A random value for a single use, such as an authorization code.
pub fn random_code() -> String {
    RandomTokens.issue().0.expose().to_owned()
}
