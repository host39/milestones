use axum::Json;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, RawQuery, State, rejection::BytesRejection};
use axum::http::{HeaderMap, StatusCode};
use milestones_contracts::{AssistantReplyDto, DetailsResponse, SaveAssistantReply};
use milestones_core::DomainError;
use milestones_database::repositories::PgAssistantReplies;
use milestones_middleware::{Caller, HttpError};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::providers::{parse, validate};

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, save))
        .routes(routes!(clear))
        .route_layer(DefaultBodyLimit::max(64 * 1024))
}

#[utoipa::path(
    get, path = "/api/v1/ai/history", tag = "providers", operation_id = "listAssistantReplies",
    security(("bearerAuth" = [])),
    responses((status = 200, description = "The account's 20 most recent saved replies", body = DetailsResponse<Vec<AssistantReplyDto>>))
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<Vec<AssistantReplyDto>>>, HttpError> {
    validate(query)?;
    let replies = PgAssistantReplies::new(state.db)
        .list(caller.user_id)
        .await?;
    Ok(Json(DetailsResponse {
        data: replies
            .into_iter()
            .map(|row| AssistantReplyDto {
                id: row.id.to_string(),
                created_at: row.created_at,
                prompt: row.prompt,
                reply: row.reply,
            })
            .collect(),
    }))
}

#[utoipa::path(
    post, path = "/api/v1/ai/history", tag = "providers", operation_id = "saveAssistantReply",
    security(("bearerAuth" = [])), request_body = SaveAssistantReply,
    responses((status = 204, description = "Reply saved"))
)]
async fn save(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<StatusCode, HttpError> {
    validate(query)?;
    let input: SaveAssistantReply = parse(&headers, body)?;
    let id = Uuid::try_parse(&input.id)
        .ok()
        .filter(|id| id.get_version_num() == 4 && id.to_string() == input.id)
        .ok_or_else(|| DomainError::validation("Enter a valid reply ID.").with_field("id"))?;
    if !valid_text(&input.prompt, 4096) || !valid_text(&input.reply, 16_000) {
        return Err(DomainError::validation("The saved reply exceeds the text limit.").into());
    }
    if state.config.provider.is_none() {
        return Err(DomainError::not_found("Provider", "assistant").into());
    }
    PgAssistantReplies::new(state.db)
        .save(caller.user_id, id, &input.prompt, &input.reply)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max_bytes
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
}

#[utoipa::path(
    post, path = "/api/v1/ai/history/clear", tag = "providers", operation_id = "clearAssistantReplies",
    security(("bearerAuth" = [])),
    responses((status = 204, description = "The caller's saved replies were cleared"))
)]
async fn clear(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
) -> Result<StatusCode, HttpError> {
    validate(query)?;
    PgAssistantReplies::new(state.db)
        .clear(caller.user_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
