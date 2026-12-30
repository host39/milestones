//! Browser transport for the same RSAuth router and guard the native API uses.

use std::str::FromStr;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, COOKIE, ORIGIN, SET_COOKIE,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use milestones_core::DomainError;
use rsauth::contracts::{DetailsResponse, SignInResponse};
use rsauth::ports::RandomTokens;
use rsauth::{AuthError, AuthService, RsAuth, SessionService, base64url, bearer};
use serde::Deserialize;
use serde_json::json;
use url::Url;
use uuid::Uuid;

use crate::deadline::within;
use crate::{HttpError, not_found};

const SESSION: &str = "__Host-milestones";
const ATTRIBUTES: &str = "Path=/; Secure; HttpOnly; SameSite=Lax";
const CSRF: &str = "x-milestones-csrf";
const OWNER: &str = "x-milestones-owner";
const FORWARD_SESSION: &str = "/api/auth/forward/session";
const FORWARD_SETUP: &str = "/api/auth/forward/setup";

pub fn forward_auth_path(path: &str) -> bool {
    matches!(path, FORWARD_SESSION | FORWARD_SETUP)
}

pub async fn browser_only_forward(request: Request, next: Next) -> Response {
    if forward_auth_path(request.uri().path()) {
        return not_found().await;
    }
    next.run(request).await
}

#[derive(Clone)]
pub struct BrowserAuth {
    origin: WebOrigin,
    /// How long the browser keeps the cookie: the longest a session can live. RSAuth ends it earlier.
    keep: u64,
    service: Arc<AuthService>,
    forward: bool,
    sessions: Option<Arc<SessionService>>,
}

impl BrowserAuth {
    pub fn new(origin: WebOrigin, auth: &RsAuth) -> Self {
        let max = auth.service().config().session_max().as_secs();
        Self {
            origin,
            keep: max.unsigned_abs(),
            service: Arc::clone(auth.service()),
            forward: auth.service().config().forward().is_some(),
            sessions: auth.sessions().cloned(),
        }
    }
}

async fn require_owner(auth: &AuthService, headers: &HeaderMap) -> Result<Uuid, HttpError> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer)
        .ok_or(AuthError::Unauthorized)?;
    // First-run accounts may still be pending. RSAuth checks the session and setup role.
    let caller = auth.identify(token).await?.user_id.as_uuid();
    if !headers
        .get_all(OWNER)
        .iter()
        .eq([caller.to_string().as_str()])
    {
        return Err(HttpError::Status {
            status: StatusCode::PRECONDITION_FAILED,
            message: "The signed-in account has changed. Check your account and try again.",
            code: "ACCOUNT_CHANGED",
        });
    }
    Ok(caller)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebOrigin(HeaderValue);

impl FromStr for WebOrigin {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let url = Url::parse(value).map_err(|_| ())?;
        if url.scheme() != "https"
            || value.contains('*')
            || url.origin().ascii_serialization() != value
        {
            return Err(());
        }
        Ok(Self(value.parse().map_err(|_| ())?))
    }
}

/// Browsers that send fetch metadata must report a same-origin request.
pub(crate) fn from_same_origin(headers: &HeaderMap) -> bool {
    !headers.contains_key("sec-fetch-site")
        || headers.get_all("sec-fetch-site").iter().eq(["same-origin"])
}

impl WebOrigin {
    pub(crate) fn value(&self) -> &HeaderValue {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        self.0.to_str().expect("parsed from text")
    }

    fn accepts(&self, request: &Request) -> bool {
        let headers = request.headers();
        if !from_same_origin(headers) {
            return false;
        }
        let read = matches!(*request.method(), Method::GET | Method::HEAD);
        if read && !headers.contains_key(ORIGIN) {
            return true;
        }
        headers.get_all(ORIGIN).iter().eq([&self.0])
            && (read || headers.get_all(CSRF).iter().eq(["1"]))
    }
}

pub async fn browser_session(
    State(auth): State<BrowserAuth>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = if auth.origin.accepts(&request) {
        dispatch(&auth, request, next).await
    } else {
        HttpError::from(DomainError::forbidden(
            "A same-origin browser request is required.",
        ))
        .into_response()
    };
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

// Only opt in known auth routes. Enabling another provider must never expose a new
// token-issuing response to browser scripts by default.
enum Endpoint {
    Forward,
    Owner(Option<Uuid>),
    Login,
    Register,
    Verify,
    Confirm,
    RegisterKey,
    Logout,
}

impl Endpoint {
    fn select(path: &str, method: &Method) -> Option<Self> {
        if path.starts_with("/api/v1/") {
            return Some(Self::Forward);
        }
        if *method == Method::POST && path == FORWARD_SESSION {
            return Some(Self::Verify);
        }
        if *method == Method::POST && path == FORWARD_SETUP {
            return Some(Self::Forward);
        }
        if *method == Method::GET && path == "/api/admin/users" {
            return Some(Self::Owner(None));
        }
        if let Some(target) = path.strip_prefix("/api/admin/users/") {
            let id = match *method {
                Method::PATCH => target,
                Method::POST => target.strip_suffix("/approve")?,
                _ => return None,
            };
            return Uuid::parse_str(id).ok().map(|id| Self::Owner(Some(id)));
        }
        let auth = path.strip_prefix("/api/auth/")?;
        // Settings lists and revokes access tokens. Creating one would show scripts its secret.
        let token = auth
            .strip_prefix("tokens/")
            .is_some_and(|id| !id.contains('/'));
        if (*method == Method::GET && auth == "tokens") || (*method == Method::DELETE && token) {
            return Some(Self::Forward);
        }
        let session = auth
            .strip_prefix("sessions/")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        if (*method == Method::GET && auth == "sessions")
            || (*method == Method::DELETE && session)
            || (*method == Method::POST && auth == "sessions/revoke-others")
        {
            return Some(Self::Owner(None));
        }
        // Encrypted accounts. These answer with sealed or public keys, never with a session.
        if matches!(auth.split('/').next(), Some("vault" | "sharing")) {
            return Some(Self::Forward);
        }
        match auth {
            "email/change" | "email/confirm" | "opaque/confirm" if *method == Method::POST => {
                Some(Self::Owner(None))
            }
            "opaque/password/start"
            | "opaque/password/finish"
            | "password/forgot"
            | "password/reset"
            | "opaque/enroll/start"
            | "opaque/enroll/finish"
                if *method == Method::POST =>
            {
                Some(Self::Forward)
            }
            "opaque/login/finish" => Some(Self::Login),
            // RSAuth mounts this route only for an enabled issuer. Its sole success is a
            // 200 SignInResponse. In particular the first-admin setup route stays private.
            "oidc/session" if *method == Method::POST => Some(Self::Verify),
            "opaque/register/finish" => Some(Self::Register),
            "mfa/verify" | "mfa/webauthn/finish" => Some(Self::Verify),
            "mfa/totp/confirm" => Some(Self::Confirm),
            "mfa/webauthn/register/finish" => Some(Self::RegisterKey),
            "logout" => Some(Self::Logout),
            "email/captcha" if *method == Method::GET => Some(Self::Forward),
            "email/device" if *method == Method::POST => Some(Self::Owner(None)),
            "setup"
            | "me"
            | "opaque/register/start"
            | "opaque/login/start"
            | "opaque/rekey/start"
            | "opaque/rekey/finish"
            | "mfa/totp/begin"
            | "mfa/webauthn/begin"
            | "mfa/webauthn/register/begin" => Some(Self::Forward),
            _ => None,
        }
    }
}

async fn dispatch(auth: &BrowserAuth, mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let Some(endpoint) = Endpoint::select(path, request.method()) else {
        return not_found().await;
    };
    if forward_auth_path(path) && !auth.forward {
        return not_found().await;
    }
    let check_owner = path == FORWARD_SETUP || matches!(endpoint, Endpoint::Owner(_));
    if request.headers().contains_key(AUTHORIZATION) {
        return HttpError::from(AuthError::Unauthorized).into_response();
    }
    let post = request.method() == Method::POST;
    let mut previous = None;
    let mut response = match forward_cookie(request.headers_mut()) {
        Ok(()) => {
            if check_owner {
                let owner = match require_owner(&auth.service, request.headers()).await {
                    Ok(owner) => owner,
                    Err(error) => return error.into_response(),
                };
                if let Endpoint::Owner(Some(target)) = endpoint {
                    return within(admin_change(request, next, owner, target)).await;
                }
            }
            if post
                && !matches!(
                    endpoint,
                    Endpoint::Forward | Endpoint::Owner(_) | Endpoint::Logout
                )
            {
                previous = request.headers().get(AUTHORIZATION).cloned();
            }
            next.run(request).await
        }
        Err(error) => HttpError::from(error).into_response(),
    };
    if !post {
        return response;
    }

    let status = response.status();
    match (endpoint, status) {
        (Endpoint::Logout, StatusCode::NO_CONTENT | StatusCode::UNAUTHORIZED) => {
            response.headers_mut().insert(SET_COOKIE, cookie("", 0));
            response
        }
        (Endpoint::Forward | Endpoint::Owner(_) | Endpoint::Logout, _)
        | (Endpoint::Login, StatusCode::ACCEPTED)
        | (Endpoint::Confirm, StatusCode::NO_CONTENT)
        | (Endpoint::RegisterKey, StatusCode::CREATED) => response,
        (_, status) if !status.is_success() => response,
        (Endpoint::Register, StatusCode::CREATED)
        | (
            Endpoint::Login | Endpoint::Verify | Endpoint::Confirm | Endpoint::RegisterKey,
            StatusCode::OK,
        ) => session(response, auth, previous.as_ref())
            .await
            .unwrap_or_else(invalid_response),
        _ => invalid_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminStatusChange {
    disabled: bool,
}

async fn admin_change(request: Request, next: Next, owner: Uuid, target: Uuid) -> Response {
    if target == owner {
        return HttpError::from(DomainError::forbidden(
            "You can only manage other accounts here.",
        ))
        .into_response();
    }
    if request.method() == Method::POST {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = to_bytes(body, 1024).await else {
        return HttpError::Status {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "Request body is too large.",
            code: "PAYLOAD_TOO_LARGE",
        }
        .into_response();
    };
    let Ok(AdminStatusChange { disabled }) = serde_json::from_slice(&bytes) else {
        return HttpError::from(DomainError::validation("Send only a disabled status."))
            .into_response();
    };
    // RSAuth can update additional fields that the browser does not expose.
    let body = Body::from(json!({ "disabled": disabled }).to_string());
    let mut request = Request::from_parts(parts, body);
    request.headers_mut().remove(CONTENT_LENGTH);
    next.run(request).await
}

pub(crate) fn forward_cookie(headers: &mut HeaderMap) -> Result<(), AuthError> {
    let mut session = None;
    for pair in headers
        .get_all(COOKIE)
        .iter()
        .flat_map(|header| header.as_bytes().split(|&byte| byte == b';'))
    {
        let mut fields = pair.trim_ascii_start().splitn(2, |&byte| byte == b'=');
        let (Some(name), Some(value)) = (fields.next(), fields.next()) else {
            continue;
        };
        if name.trim_ascii_end() != SESSION.as_bytes() {
            continue;
        }
        let value = std::str::from_utf8(value).map_err(|_| AuthError::Unauthorized)?;
        if session.is_some() || name != SESSION.as_bytes() || !valid(value) {
            return Err(AuthError::Unauthorized);
        }
        session = Some(value);
    }
    if let Some(token) = session {
        let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| AuthError::Unauthorized)?;
        bearer.set_sensitive(true);
        headers.insert(AUTHORIZATION, bearer);
    }
    headers.remove(COOKIE);
    Ok(())
}

fn valid(token: &str) -> bool {
    base64url::decode(token).is_some_and(|bytes| bytes.len() == RandomTokens::BYTES)
}

fn cookie(token: &str, seconds: u64) -> HeaderValue {
    let header = format!("{SESSION}={token}; {ATTRIBUTES}; Max-Age={seconds}");
    let mut header =
        HeaderValue::from_str(&header).expect("base64url token and static cookie attributes");
    header.set_sensitive(true);
    header
}

async fn session(
    response: Response,
    auth: &BrowserAuth,
    previous: Option<&HeaderValue>,
) -> Option<Response> {
    let (mut parts, body) = response.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await.ok()?;
    let DetailsResponse { data: signed } =
        serde_json::from_slice::<DetailsResponse<SignInResponse>>(&bytes).ok()?;
    if !valid(&signed.token) {
        return None;
    }
    let mut data = json!({ "user": signed.user, "expiresAt": signed.expires_at });
    if let Some(rekey) = signed.rekey {
        data["rekey"] = rekey.into();
    }
    if let Some(device) = signed.device {
        data["device"] = device.into();
    }
    let body = serde_json::to_vec(&DetailsResponse { data }).ok()?;
    if let Some((sessions, token)) = auth.sessions.as_ref().zip(
        previous
            .and_then(|header| header.to_str().ok())
            .and_then(bearer),
    ) && token != signed.token
        && let Ok(principal) = auth.service.identify(token).await
        && principal.user_id.as_uuid() == signed.user.id
        && sessions.logout(&principal).await.is_err()
    {
        tracing::warn!("middleware.auth.previous-session.revoke-failed");
    }
    parts.headers.remove(CONTENT_LENGTH);
    parts
        .headers
        .insert(SET_COOKIE, cookie(&signed.token, auth.keep));
    Some(Response::from_parts(parts, Body::from(body)))
}

fn invalid_response() -> Response {
    HttpError::from(DomainError::internal(
        "middleware.auth.session-invalid",
        "Unexpected sign-in response",
    ))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_malformed_cookies_do_not_hide_the_session() {
        let token = base64url::encode(&[3; RandomTokens::BYTES]);
        let mut cookie = b"missing-separator; other=\xff; ".to_vec();
        cookie.extend_from_slice(format!("{SESSION}={token}").as_bytes());
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, HeaderValue::from_bytes(&cookie).unwrap());
        forward_cookie(&mut headers).unwrap();
        assert_eq!(headers[AUTHORIZATION], format!("Bearer {token}"));
        assert!(!headers.contains_key(COOKIE));

        headers.append(
            COOKIE,
            HeaderValue::from_str(&format!("{SESSION}={token}; {SESSION}={token}")).unwrap(),
        );
        assert!(matches!(
            forward_cookie(&mut headers),
            Err(AuthError::Unauthorized)
        ));
    }
}
