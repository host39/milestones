//! Bounded identity checks and atomic writes for device-encrypted imports.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Request, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_LENGTH;
use axum::middleware::from_fn;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use milestones_contracts::sealed::{
    ArchiveOperationDto, BackupCollisionRequest, BackupReplacementDto, SaveSealedRequest,
    SavedRecordsDto, SpacePositionDto,
};
use milestones_contracts::{DetailsResponse, ErrorResponse};
use milestones_core::domains::sealed::{
    BackupAudit, BackupReplacement, BackupTransfer, MAX_SEALED_BODY, SpacePosition, history_changed,
};
use milestones_core::{DomainError, DomainResult, MAX_BACKUP_ROWS};
use milestones_middleware::{Caller, HttpError, JsonBody, deadline};
use serde::de::DeserializeOwned;
use tokio::fs::File;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::admission::Work;
use crate::config::AppState;
use crate::routes::attachments::body;
use crate::routes::sealed::{change, details, saved_records, sharing_request, sharing_save};
use crate::sealed::{ReplaceSnapshot, SharingAsker};
use rsauth::AuthUser;

const MAX_BODY: usize = MAX_SEALED_BODY;
const RECEIVE: Duration = Duration::from_secs(5 * 60);
// 36 UUID characters, two quotes and a comma per ID, plus the JSON object.
const MAX_COLLISION_BODY: usize = 39 * MAX_BACKUP_ROWS + 16;

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(collisions))
        .routes(routes!(position))
        .route_layer(DefaultBodyLimit::max(MAX_COLLISION_BODY))
        .route_layer(from_fn(deadline))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(restore))
                .route_layer(DefaultBodyLimit::max(MAX_BODY)),
        )
}

/// Only the requested identities already reserved outside the destination account.
#[utoipa::path(
    post, path = "/api/v1/sealed/backup-collisions", tag = "encryption",
    operation_id = "previewBackupCollisions",
    security(("bearerAuth" = [])),
    request_body = BackupCollisionRequest,
    responses(
        (status = 200, body = DetailsResponse<Vec<Uuid>>),
        (status = 400, description = "Invalid backup IDs", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 429, description = "Too many backup previews in a short time", body = ErrorResponse)
    )
)]
async fn collisions(
    State(state): State<AppState>,
    caller: Caller,
    JsonBody(input): JsonBody<BackupCollisionRequest>,
) -> Result<Json<DetailsResponse<Vec<Uuid>>>, HttpError> {
    let ids = state
        .encryption
        .service
        .backup_collisions(caller.user_id, &input.ids)
        .await?;
    Ok(details(ids))
}

/// What would be replaced. Incoming shares belong to their original owners.
#[utoipa::path(
    get, path = "/api/v1/sealed/backup-position", tag = "encryption",
    operation_id = "previewBackupPosition",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, body = DetailsResponse<BackupReplacementDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse)
    )
)]
async fn position(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<DetailsResponse<BackupReplacementDto>>, HttpError> {
    let key_id = state
        .encryption
        .require_vault(caller.user_id)
        .await?
        .kid
        .to_string();
    let position = state
        .encryption
        .service
        .backup_position(caller.user_id)
        .await?;
    Ok(details(BackupReplacementDto {
        key_id,
        owned_revision: position.owned_revision,
        spaces: position
            .spaces
            .into_iter()
            .map(|(id, history, seq)| SpacePositionDto { id, history, seq })
            .collect(),
    }))
}

fn too_large() -> HttpError {
    HttpError::Status {
        status: StatusCode::PAYLOAD_TOO_LARGE,
        message: "Request body is too large.",
        code: "PAYLOAD_TOO_LARGE",
    }
}

fn storage_error(error: std::io::Error) -> DomainError {
    DomainError::internal("api.sealed.scratch.failed", error)
}

async fn scratch(state: &AppState) -> DomainResult<(File, File)> {
    if let Some(storage) = state.attachments.as_deref() {
        let (writer, reader) = storage.scratch().await?;
        return Ok((writer, File::from_std(reader)));
    }
    // A standalone server may have no attachment directory. The anonymous
    // file closes on cancellation and works on Windows as well as Unix.
    let file = tokio::task::spawn_blocking(tempfile::tempfile)
        .await
        .map_err(|error| DomainError::internal("api.sealed.worker.failed", error))?
        .map_err(storage_error)?;
    let reader = file.try_clone().map_err(storage_error)?;
    Ok((File::from_std(file), File::from_std(reader)))
}

async fn stage(request: Request, state: &AppState) -> Result<(Request, usize), HttpError> {
    if request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|size| size > MAX_BODY as u64)
    {
        return Err(too_large());
    }
    let (parts, input) = request.into_parts();
    let (mut writer, mut reader) = scratch(state).await?;
    let mut remaining = MAX_BODY;
    let mut frames = input.into_data_stream();
    while let Some(frame) = frames.next().await {
        let bytes = frame.map_err(|_| DomainError::validation("Invalid JSON request body."))?;
        remaining = remaining.checked_sub(bytes.len()).ok_or_else(too_large)?;
        writer.write_all(&bytes).await.map_err(storage_error)?;
    }
    writer.flush().await.map_err(storage_error)?;
    reader.rewind().await.map_err(storage_error)?;
    Ok((
        Request::from_parts(parts, body(reader)),
        MAX_BODY - remaining,
    ))
}

pub(super) async fn receive<T: DeserializeOwned>(
    request: Request,
    state: &AppState,
    caller: Caller,
) -> Result<(T, Arc<Work>, rsauth::HeldBody), HttpError> {
    let queue = &state.encryption.restores;
    let turn = queue.reserve(caller.user_id).await?;
    let (request, bytes) = tokio::time::timeout(RECEIVE, stage(request, state))
        .await
        .map_err(|_| HttpError::Status {
            status: StatusCode::REQUEST_TIMEOUT,
            message: "The request took too long",
            code: "REQUEST_TIMEOUT",
        })??;
    let permit = Arc::new(queue.start(turn).await);
    let mut held = state
        .encryption
        .auth
        .service()
        .hold_body(caller.user_id.into());
    held.take(bytes)?;
    let JsonBody(input) = JsonBody::<T>::from_request(request, state).await?;
    Ok((input, permit, held))
}

/// Saves a large edit or a restored backup, all of it or none. The request has a byte limit
/// instead of the record count limit for ordinary edits.
#[utoipa::path(
    post, path = "/api/v1/sealed/restore", tag = "encryption", operation_id = "restoreSealedRecords",
    security(("bearerAuth" = [])),
    request_body = SaveSealedRequest,
    responses(
        (status = 200, description = "Saved records and their committed space positions", body = DetailsResponse<SavedRecordsDto>),
        (status = 400, description = "Invalid record", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The role does not allow one of the changes", body = ErrorResponse),
        (status = 404, description = "No such space", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore, SEALED_CONFLICT when a version is not the next one, ENCRYPTION_KEY_REPLACED for another key than the current one", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "BACKUP_CONFLICT, FILE_MISSING, RECORD_ID_RESERVED or SEALED_QUOTA_EXCEEDED", body = ErrorResponse),
        (status = 429, description = "ENCRYPTION_BUSY", body = ErrorResponse),
        (status = 503, description = "This server does not offer encryption", body = ErrorResponse)
    )
)]
async fn restore(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> Result<Response, HttpError> {
    let encryption = &state.encryption;
    encryption
        .service
        .require_initialized(caller.user_id)
        .await?;
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(peer)| peer.ip());
    let user = request.extensions().get::<AuthUser>().cloned();
    let (mut input, _permit, _held) = receive::<SaveSealedRequest>(request, &state, caller).await?;
    match (input.archive, &input.transfer, &input.replacement) {
        (None, None, None) | (Some(ArchiveOperationDto::Merge), _, None) => {}
        (Some(ArchiveOperationDto::Replace), None, Some(_)) => {}
        _ => {
            return Err(
                DomainError::validation("Choose one backup restore operation.")
                    .with_field("archive")
                    .into(),
            );
        }
    }
    let audit = input.archive.map(|_| BackupAudit { peer });
    let result = if let (Some(position), Some(audit)) = (input.replacement.take(), audit) {
        replace(&state, caller, user.as_ref(), input, position, audit)
            .await
            .map(|saved| details(saved).into_response())
    } else if input.sharing.is_some() {
        let user = user.as_ref().ok_or_else(crate::hosted::write_required)?;
        sharing_save(
            &state,
            caller.user_id,
            SharingAsker::Person(user.principal()),
            input,
            MAX_BACKUP_ROWS,
            audit,
        )
        .await
    } else {
        apply(&state, caller, input, audit)
            .await
            .map(|positions| saved_records(positions).into_response())
    };
    if result.is_err()
        && let Some(audit) = audit
    {
        state.audit.failed_restore(caller.user_id, audit).await;
    }
    result
}

async fn apply(
    state: &AppState,
    caller: Caller,
    input: SaveSealedRequest,
    audit: Option<BackupAudit>,
) -> Result<Vec<SpacePosition>, HttpError> {
    let encryption = &state.encryption;
    let transfer = input
        .transfer
        .map(|transfer| BackupTransfer::checked(transfer.sources, transfer.destinations))
        .transpose()?;
    let changes = input
        .changes
        .into_iter()
        .map(change)
        .collect::<DomainResult<Vec<_>>>()?;
    let spaces = encryption
        .service
        .check_restored(caller.user_id, &changes)
        .await?;
    let _keys = encryption.guard_records(caller.user_id).await?;
    encryption
        .admit_account_records(caller.user_id, &changes)
        .await?;
    let positions = encryption
        .service
        .push_transfer(caller.user_id, &spaces, &changes, transfer.as_ref(), audit)
        .await?;
    tracing::info!(user_id = %caller.user_id, changes = changes.len(), "api.sealed.restored");
    Ok(positions)
}

async fn replace(
    state: &AppState,
    caller: Caller,
    user: Option<&AuthUser>,
    input: SaveSealedRequest,
    position: BackupReplacementDto,
    audit: BackupAudit,
) -> Result<SavedRecordsDto, HttpError> {
    let expected = BackupReplacement {
        owned_revision: position.owned_revision,
        spaces: position
            .spaces
            .into_iter()
            .map(|space| (space.id, space.history, space.seq))
            .collect(),
    };
    let changes = input
        .changes
        .into_iter()
        .map(change)
        .collect::<DomainResult<Vec<_>>>()?;
    let (placements, groups) =
        match input.sharing.map(sharing_request).transpose()? {
            Some((rows, groups)) => {
                if !rows.ended.is_empty() || !rows.invited.is_empty() || !rows.removed.is_empty() {
                    return Err(DomainError::validation(
                        "A replacement can only place private goals and projects.",
                    )
                    .with_field("sharing")
                    .into());
                }
                if !expected.spaces.iter().any(|(id, history, _)| {
                    *id == caller.user_id && *history == rows.account_history
                }) {
                    return Err(history_changed().into());
                }
                (rows.placed, groups)
            }
            None => (Vec::new(), None),
        };
    state
        .encryption
        .replace_snapshot(ReplaceSnapshot {
            account: caller.user_id,
            principal: user.map(AuthUser::principal),
            expected: &expected,
            key_id: &position.key_id,
            changes: &changes,
            placements: &placements,
            groups,
            audit,
        })
        .await
}
