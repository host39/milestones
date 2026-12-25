//! Authorize an app with its own RSAuth access token and Milestones project limits.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use milestones_contracts::{DetailsResponse, ListResponse};
use milestones_core::DomainError;
use milestones_core::domains::mcp::McpSettings;
use milestones_middleware::{HttpError, JsonBody};
use milestones_planning::input::record_id;
use rsauth::contracts::{AccessTokenResponse, AccessTokenScope, CreatedAccessTokenResponse};
use rsauth::{
    AccessToken, AccessTokenId, AccessTokenService, AuthError, AuthUser, NewAccessToken, Principal,
    Scope,
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::BrowserRequest;
use crate::config::AppState;
use crate::routes::mcp::Mcp;

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create, disconnect_all))
        .routes(routes!(disconnect_one))
}

fn token_service(mcp: &Mcp) -> Result<&AccessTokenService, HttpError> {
    mcp.tokens
        .as_deref()
        .ok_or_else(|| AuthError::not_found("AI access").into())
}

fn public_token(token: AccessToken) -> AccessTokenResponse {
    AccessTokenResponse {
        id: token.id.as_uuid(),
        name: token.name,
        scopes: token
            .scopes
            .iter()
            .filter_map(|scope| AccessTokenScope::parse(scope.as_str()))
            .collect(),
        created_at: token.created_at,
        expires_at: token.expires_at,
        last_used_at: token.last_used_at,
    }
}

pub(super) async fn listed(
    mcp: &Mcp,
    caller: &Principal,
) -> Result<Vec<AccessTokenResponse>, HttpError> {
    let tokens = token_service(mcp)?.list(caller).await?;
    let ids = mcp.access.connection_ids(caller.user_id.as_uuid()).await?;
    Ok(tokens
        .into_iter()
        .filter(|token| ids.contains(&token.id.as_uuid()))
        .map(public_token)
        .collect())
}

#[utoipa::path(
    get, path = "/api/v1/mcp/connections", tag = "mcp", operation_id = "listMcpConnections",
    security(("bearerAuth" = [])),
    responses((status = 200, description = "AI connections", body = ListResponse<AccessTokenResponse>))
)]
async fn list(
    State(state): State<AppState>,
    caller: AuthUser,
) -> Result<Json<ListResponse<AccessTokenResponse>>, HttpError> {
    let items = listed(&state.mcp, &caller).await?;
    Ok(Json(ListResponse {
        total: items.len() as u64,
        items,
    }))
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewConnection {
    name: String,
    write: bool,
    allow_destructive: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    project_ids: Option<Vec<String>>,
    expires_in_days: Option<u32>,
}

#[utoipa::path(
    post, path = "/api/v1/mcp/connections", tag = "mcp", operation_id = "createMcpConnection",
    security(("bearerAuth" = [])), request_body = NewConnection,
    responses((status = 201, description = "AI token shown once", body = DetailsResponse<CreatedAccessTokenResponse>))
)]
async fn create(
    State(state): State<AppState>,
    caller: AuthUser,
    browser: Option<Extension<BrowserRequest>>,
    JsonBody(input): JsonBody<NewConnection>,
) -> Result<
    (
        StatusCode,
        Json<DetailsResponse<CreatedAccessTokenResponse>>,
    ),
    HttpError,
> {
    if browser.is_some() {
        return Err(AuthError::not_found("AI token issuance").into());
    }
    let mcp = &state.mcp;
    let tokens = token_service(mcp)?;
    let projects = input
        .project_ids
        .map(|ids| {
            ids.iter()
                .take(McpSettings::MAX_PROJECTS + 1)
                .map(|id| record_id("projectIds", id))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let limits = McpSettings::new(true, input.write && input.allow_destructive, projects)?;
    let mut scopes = vec![Scope::Read];
    if input.write {
        scopes.push(Scope::Write);
    }
    let days = input.expires_in_days.unwrap_or(mcp.token_days.min(90));
    let created = tokens
        .create(&caller, NewAccessToken::new(&input.name, scopes, days))
        .await?;
    let owner = caller.user_id.as_uuid();
    let token = &created.access_token;
    if let Err(error) = mcp
        .access
        .record_connection(
            owner,
            token.id.as_uuid(),
            token.expires_at.as_microsecond(),
            &limits,
            false,
        )
        .await
    {
        if let Err(revoke) = tokens.revoke(&caller, token.id).await {
            tracing::error!(error = %revoke, "api.mcp.connection.revoke.failed");
        }
        return Err(error.into());
    }
    Ok((
        StatusCode::CREATED,
        Json(DetailsResponse {
            data: CreatedAccessTokenResponse {
                token: created.token.expose().to_owned(),
                access_token: public_token(created.access_token),
            },
        }),
    ))
}

#[utoipa::path(
    delete, path = "/api/v1/mcp/connections", tag = "mcp", operation_id = "disconnectAllMcpConnections",
    security(("bearerAuth" = [])),
    responses((status = 204, description = "All AI connections revoked"))
)]
async fn disconnect_all(
    State(state): State<AppState>,
    caller: AuthUser,
) -> Result<StatusCode, HttpError> {
    disconnect(&state.mcp, &caller, None).await
}

#[utoipa::path(
    delete, path = "/api/v1/mcp/connections/{id}", tag = "mcp", operation_id = "disconnectMcpConnection",
    params(("id" = Uuid, Path)), security(("bearerAuth" = [])),
    responses((status = 204, description = "AI connection revoked"))
)]
async fn disconnect_one(
    State(state): State<AppState>,
    caller: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, HttpError> {
    disconnect(&state.mcp, &caller, Some(id)).await
}

async fn disconnect(
    mcp: &Mcp,
    caller: &Principal,
    token: Option<Uuid>,
) -> Result<StatusCode, HttpError> {
    let tokens = token_service(mcp)?;
    let owner = caller.user_id.as_uuid();
    let ids = mcp.access.disconnect(owner, token).await?;
    if let Some(id) = token
        && ids.is_empty()
    {
        return Err(DomainError::not_found("AI connection", id.to_string()).into());
    }
    for id in ids {
        match tokens.revoke(caller, AccessTokenId::from(id)).await {
            Ok(()) | Err(AuthError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        mcp.access.forget_connection(owner, id).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
