//! OAuth 2.1 sign-in for MCP clients, as the MCP authorization specification asks for it.
//!
//! A person approves a client on the consent page with their web session. The access token is an
//! ordinary personal access token, so RSAuth stores, limits, lists and revokes it.

mod client;
mod codes;
mod page;

use axum::extract::rejection::{FormRejection, JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Form, Query, State};
use axum::http::header::{HeaderValue, LOCATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{from_fn, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use milestones_core::domains::mcp::McpSettings;
use milestones_middleware::Connections;
use rsauth::AuthError;
use serde::Deserialize;
use serde_json::json;
use url::Url;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::mcp::connections::listed;
use crate::routes::mcp::oauth::client::{Client, Registration};
use crate::routes::mcp::oauth::codes::{Approved, Codes, proves};
use crate::routes::mcp::oauth::page::{consent, problem};
use crate::routes::private;

const READ: &str = "read";
const WRITE: &str = "write";

/// An OAuth error code with its description.
#[derive(Debug)]
struct Refusal(&'static str, &'static str);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let body = json!({"error": self.0, "error_description": self.1});
        (StatusCode::BAD_REQUEST, Json(body)).into_response()
    }
}

#[derive(Clone)]
struct Authority {
    connections: Connections,
    codes: Codes,
}

pub(crate) fn router(connections: Connections) -> Router<AppState> {
    let resource = get(resource_metadata);
    Router::new()
        .route("/.well-known/oauth-protected-resource", resource.clone())
        .route("/.well-known/oauth-protected-resource/mcp", resource)
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/oauth/register", post(register))
        .route("/oauth/authorize", get(ask).post(decide))
        .route("/oauth/token", post(token))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .route_layer(from_fn(milestones_middleware::deadline))
        .layer(map_response(private))
        .layer(Extension(Authority {
            connections,
            codes: Codes::default(),
        }))
}

/// Tell clients where to sign in when `/mcp` refuses their token.
pub(crate) fn challenge(origin: &str) -> HeaderValue {
    let value = format!(
        "Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource/mcp\", \
         scope=\"{READ} {WRITE}\""
    );
    HeaderValue::from_str(&value).expect("a web origin is header text")
}

pub(crate) fn with_challenge(challenge: &HeaderValue, mut response: Response) -> Response {
    if response.status() == StatusCode::UNAUTHORIZED {
        let headers = response.headers_mut();
        headers.insert(WWW_AUTHENTICATE, challenge.clone());
    }
    response
}

async fn resource_metadata(Extension(authority): Extension<Authority>) -> Response {
    let origin = authority.connections.origin();
    Json(json!({
        "resource": format!("{origin}/mcp"),
        "resource_name": "Milestones",
        "authorization_servers": [origin],
        "scopes_supported": [READ, WRITE],
        "bearer_methods_supported": ["header"],
    }))
    .into_response()
}

async fn metadata(Extension(authority): Extension<Authority>) -> Response {
    let origin = authority.connections.origin();
    Json(json!({
        "issuer": origin,
        "authorization_endpoint": format!("{origin}/oauth/authorize"),
        "token_endpoint": format!("{origin}/oauth/token"),
        "registration_endpoint": format!("{origin}/oauth/register"),
        "scopes_supported": [READ, WRITE],
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
    }))
    .into_response()
}

async fn register(input: Result<Json<Registration>, JsonRejection>) -> Response {
    let Ok(Json(input)) = input else {
        return Refusal("invalid_client_metadata", "Send client metadata as JSON.").into_response();
    };
    match Client::register(input) {
        Ok(client) => (
            StatusCode::CREATED,
            Json(json!({
                "client_id": client.id(),
                "client_name": client.name,
                "redirect_uris": client.redirects,
                "grant_types": ["authorization_code"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            })),
        )
            .into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

#[derive(Deserialize)]
struct AuthorizeRequest {
    client_id: String,
    redirect_uri: String,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

impl AuthorizeRequest {
    /// What the consent form sends back.
    fn fields(&self) -> [(&'static str, Option<&str>); 8] {
        [
            ("client_id", Some(&self.client_id)),
            ("redirect_uri", Some(&self.redirect_uri)),
            ("response_type", self.response_type.as_deref()),
            ("code_challenge", self.code_challenge.as_deref()),
            (
                "code_challenge_method",
                self.code_challenge_method.as_deref(),
            ),
            ("state", self.state.as_deref()),
            ("scope", self.scope.as_deref()),
            ("resource", self.resource.as_deref()),
        ]
    }

    fn asks(&self, scope: &str) -> bool {
        self.scope
            .as_deref()
            .is_some_and(|scopes| scopes.split(' ').any(|asked| asked == scope))
    }

    /// The client and its redirect. Without both, errors must stay on our own page.
    fn client(&self) -> Option<(Client, Url)> {
        let client = Client::parse(&self.client_id)?;
        let redirect = client.redirect(&self.redirect_uri)?;
        Some((client, redirect))
    }

    /// The PKCE challenge of a request that the server supports.
    fn challenge(&self, origin: &str) -> Result<&str, Refusal> {
        if self.response_type.as_deref() != Some("code") {
            return Err(Refusal(
                "unsupported_response_type",
                "Use response_type code.",
            ));
        }
        if self
            .resource
            .as_deref()
            .is_some_and(|resource| !names_mcp(origin, resource))
        {
            return Err(Refusal(
                "invalid_target",
                "This server only serves its own /mcp.",
            ));
        }
        self.code_challenge
            .as_deref()
            .filter(|challenge| challenge.len() == 43)
            .filter(|challenge| {
                rsauth::base64url::decode(challenge).is_some_and(|bytes| bytes.len() == 32)
            })
            .filter(|_| self.code_challenge_method.as_deref() == Some("S256"))
            .ok_or(Refusal("invalid_request", "Use PKCE with S256."))
    }

    fn redirect(&self, origin: &str, mut target: Url, answer: &[(&str, &str)]) -> Response {
        {
            let mut query = target.query_pairs_mut();
            query.extend_pairs(answer);
            if let Some(state) = &self.state {
                query.append_pair("state", state);
            }
            query.append_pair("iss", origin);
        }
        // 303 turns the form's POST into a GET. A URL is ASCII once serialized.
        let location = HeaderValue::from_str(target.as_str()).expect("serialized URL");
        (StatusCode::SEE_OTHER, [(LOCATION, location)]).into_response()
    }
}

fn names_mcp(origin: &str, resource: &str) -> bool {
    let resource = resource.trim_end_matches('/');
    resource == origin || resource.strip_prefix(origin) == Some("/mcp")
}

fn unknown_client(destination: Option<&str>) -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "The app sent an unknown client or redirect address. Remove the connection in the app and add it again.",
        destination,
    )
}

fn refused(error: &AuthError, destination: &Url) -> Response {
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let message = match error {
        AuthError::Unauthorized => {
            "Sign in to Milestones in this browser first. Then reload this page.".to_owned()
        }
        AuthError::ReauthRequired => {
            "You signed in too long ago to connect an app. Sign out of Milestones, sign in again, and then start again from the app.".to_owned()
        }
        error => error.public_message(),
    };
    if status.is_server_error() {
        tracing::error!(error = ?error, "api.mcp.oauth.failed");
    }
    problem(status, &message, Some(destination.as_str()))
}

async fn settings(state: &AppState, owner: Uuid) -> Result<McpSettings, Response> {
    state.mcp.access.settings(owner).await.map_err(|error| {
        tracing::error!(error = %error, "api.mcp.oauth.settings.failed");
        problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Milestones could not finish this. Try again later.",
            None,
        )
    })
}

/// Show the consent page. This changes nothing, so another site may link to it.
async fn ask(
    State(state): State<AppState>,
    Extension(Authority { connections, .. }): Extension<Authority>,
    headers: HeaderMap,
    query: Result<Query<AuthorizeRequest>, QueryRejection>,
) -> Response {
    let Ok(Query(request)) = query else {
        return unknown_client(None);
    };
    let Some((client, redirect)) = request.client() else {
        return unknown_client(Some(&request.redirect_uri));
    };
    let origin = connections.origin();
    if let Err(Refusal(_, message)) = request.challenge(origin) {
        return problem(StatusCode::BAD_REQUEST, message, Some(redirect.as_str()));
    }
    let session = match connections.session(&headers).await {
        Ok(session) => session,
        Err(error) => return refused(&error, &redirect),
    };
    let settings = match settings(&state, session.user_id()).await {
        Ok(settings) => settings,
        Err(response) => return response,
    };
    let paused = if settings.enabled {
        Vec::new()
    } else {
        match listed(&state.mcp, session.principal()).await {
            Ok(tokens) => tokens.into_iter().map(|token| token.name).collect(),
            Err(error) => return error.into_response(),
        }
    };
    consent(
        &request,
        &client,
        &redirect,
        session.username(),
        session.user_id(),
        &settings,
        &paused,
    )
}

#[derive(Deserialize)]
struct Decision {
    #[serde(flatten)]
    request: AuthorizeRequest,
    account: Uuid,
    decision: String,
    write: Option<String>,
}

async fn decide(
    State(state): State<AppState>,
    Extension(Authority { connections, codes }): Extension<Authority>,
    headers: HeaderMap,
    form: Result<Form<Decision>, FormRejection>,
) -> Response {
    if !connections.submitted(&headers) {
        return problem(
            StatusCode::FORBIDDEN,
            "This form did not come from Milestones. Start again from the app.",
            None,
        );
    }
    let Ok(Form(Decision {
        request,
        account,
        decision,
        write,
    })) = form
    else {
        return unknown_client(None);
    };
    let Some((client, redirect)) = request.client() else {
        return unknown_client(Some(&request.redirect_uri));
    };
    let origin = connections.origin();
    let challenge = match request.challenge(origin) {
        Ok(challenge) => challenge.to_owned(),
        Err(Refusal(_, message)) => {
            return problem(StatusCode::BAD_REQUEST, message, Some(redirect.as_str()));
        }
    };
    let session = match connections.session(&headers).await {
        Ok(session) => session,
        Err(error) => return refused(&error, &redirect),
    };
    if session.user_id() != account {
        return problem(
            StatusCode::PRECONDITION_FAILED,
            "The signed-in account changed. Start again from the app.",
            Some(redirect.as_str()),
        );
    }
    if decision == "deny" {
        return request.redirect(origin, redirect, &[("error", "access_denied")]);
    }
    if decision != "allow" {
        return problem(
            StatusCode::BAD_REQUEST,
            "Choose Allow or Cancel before continuing.",
            Some(redirect.as_str()),
        );
    }
    let name = format!("{} (MCP)", client.name);
    let limits = match settings(&state, session.user_id()).await {
        Ok(limits) => limits,
        Err(response) => return response,
    };
    let connection = match connections.connect(&session, &name, write.is_some()).await {
        Ok(connection) => connection,
        Err(error) => return refused(&error, &redirect),
    };
    if let Err(error) = state
        .mcp
        .access
        .record_connection(
            session.user_id(),
            connection.id(),
            connection.expires_at,
            &limits,
            true,
        )
        .await
    {
        connections.disconnect(&connection).await;
        tracing::warn!(error = %error, "api.mcp.oauth.connection.failed");
        return problem(
            StatusCode::CONFLICT,
            "Couldn’t save this connection. Check your AI app settings and start again from the app.",
            Some(redirect.as_str()),
        );
    }
    let approved = Approved {
        client_id: request.client_id.clone(),
        redirect_uri: request.redirect_uri.clone(),
        challenge,
    };
    match codes.issue(&connections, approved, connection) {
        Ok(code) => request.redirect(origin, redirect, &[("code", &code)]),
        Err(connection) => {
            connections.disconnect(&connection).await;
            problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "Milestones could not finish this. Try again later.",
                Some(redirect.as_str()),
            )
        }
    }
}

#[derive(Deserialize)]
struct Exchange {
    grant_type: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    redirect_uri: String,
    #[serde(default)]
    code_verifier: String,
    resource: Option<String>,
}

async fn token(
    Extension(Authority { connections, codes }): Extension<Authority>,
    form: Result<Form<Exchange>, FormRejection>,
) -> Response {
    let Ok(Form(input)) = form else {
        return Refusal("invalid_request", "Send the exchange as a form.").into_response();
    };
    if input.grant_type != "authorization_code" {
        return Refusal("unsupported_grant_type", "Use an authorization code.").into_response();
    }
    let unusable = Refusal("invalid_grant", "The code is unknown, used or expired.");
    let Some((approved, connection)) = codes.take(&input.code) else {
        return unusable.into_response();
    };
    let matches = approved.client_id == input.client_id
        && approved.redirect_uri == input.redirect_uri
        && proves(&input.code_verifier, &approved.challenge)
        && input
            .resource
            .is_none_or(|resource| names_mcp(connections.origin(), &resource));
    if !matches {
        // Someone else may hold this code, so it must not work again.
        connections.disconnect(&connection).await;
        return unusable.into_response();
    }
    let scope = if connection.writable {
        format!("{READ} {WRITE}")
    } else {
        READ.to_owned()
    };
    Json(json!({
        "access_token": connection.secret.expose(),
        "token_type": "Bearer",
        "expires_in": connection.expires_in_seconds,
        "scope": scope,
    }))
    .into_response()
}
