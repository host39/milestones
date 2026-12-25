//! Files of encrypted accounts. The device seals each one with a key of its own, which is in the
//! sealed record of the attachment, together with the name and type of the file.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, Request, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use milestones_contracts::sealed::IdDto;
use milestones_contracts::{DetailsResponse, ErrorResponse};
use milestones_core::domains::sealed::{
    ObservedAccount, SEALED_HISTORY_CHANGED, SealedFile, history_changed,
};
use milestones_core::{DomainError, Role};
use milestones_database::repositories::{ATTACHMENT_QUOTA_EXCEEDED, FilePurpose};
use milestones_middleware::{Caller, HttpError};
use milestones_planning::input::ResourceId;
use serde::Deserialize;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::attachments::upload::large;
use crate::routes::attachments::{body, storage};
use crate::routes::sealed::{AccountHistory, details, observed};
use crate::storage::Upload;

/// How a sealed file starts, which tells a plaintext upload apart from it.
const SEALED: &[u8] = b"RSF1";

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(upload))
        .routes(routes!(download))
        .routes(routes!(upload_plain))
        .routes(routes!(download_plain))
}

fn invalid() -> HttpError {
    DomainError::validation("Send an encrypted file.")
        .with_field("file")
        .into()
}

/// Writes the body of `request` and returns its size.
async fn receive(
    request: Request,
    file: &mut File,
    upload: &mut Upload,
    limit: u64,
    starts_with: &[u8],
) -> Result<i64, HttpError> {
    let mut start: Vec<u8> = Vec::with_capacity(starts_with.len());
    let mut size = 0u64;
    let mut frames = request.into_body().into_data_stream();
    while let Some(frame) = frames.next().await {
        let bytes = frame.map_err(|_| invalid())?;
        size += bytes.len() as u64;
        if size > limit {
            return Err(large());
        }
        upload.cover(size).await?;
        start.extend(bytes.iter().take(starts_with.len() - start.len()));
        file.write_all(&bytes)
            .await
            .map_err(|error| DomainError::internal("api.sealed.file.write.failed", error))?;
    }
    if start != starts_with {
        return Err(invalid());
    }
    i64::try_from(size).map_err(|_| large())
}

async fn store(
    state: &AppState,
    caller: Option<ObservedAccount>,
    space: Uuid,
    owner: Uuid,
    request: Request,
    plain: bool,
) -> Result<Response, HttpError> {
    let (storage, _) = storage(state)?;
    let limit = state.config.attachment_max_bytes;
    let (limit, starts_with) = if plain {
        (limit, &[][..])
    } else {
        // Every 64 KiB grow by 16 bytes, and there is a short header.
        (limit + limit / 4096 + 64, SEALED)
    };
    let size = request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .unwrap_or(0);
    if size > limit {
        return Err(large());
    }
    let purpose = if plain {
        FilePurpose::Plain
    } else {
        FilePurpose::Sealed
    };
    let (mut upload, mut file) = storage
        .start(
            caller.map_or(owner, |account| account.id),
            owner,
            purpose,
            state.config.attachment_owner_max_bytes,
            size,
            size,
        )
        .await?;
    let size = match receive(request, &mut file, &mut upload, limit, starts_with).await {
        Ok(size) => size,
        Err(error) => {
            drop(file);
            upload.discard().await;
            return Err(error);
        }
    };
    upload.sync(file).await?;
    let added = state
        .encryption
        .service
        .add_file(caller, space, upload.id, SealedFile { owner, size }, plain)
        .await;
    if let Err(error) = added {
        // Another failure may hide that the row was saved, and the file with it.
        if matches!(
            error.code(),
            ATTACHMENT_QUOTA_EXCEEDED | SEALED_HISTORY_CHANGED | "FORBIDDEN" | "UNAUTHORIZED"
        ) {
            upload.discard().await;
        }
        return Err(error.into());
    }
    let id = upload.id;
    upload.publish().await?;
    Ok((StatusCode::CREATED, details(IdDto { id })).into_response())
}

fn answer(file: File, size: i64) -> Response {
    (
        [
            (CONTENT_TYPE, "application/octet-stream".to_owned()),
            (CONTENT_LENGTH, size.to_string()),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        body(file),
    )
        .into_response()
}

async fn open(state: &AppState, owner: Uuid, id: Uuid, size: i64) -> Result<Response, HttpError> {
    let (storage, _) = storage(state)?;
    let bytes = u64::try_from(size)
        .map_err(|error| DomainError::internal("api.sealed.file.size.invalid", error))?;
    Ok(answer(storage.read_file(owner, id, bytes).await?, size))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct UploadHistory {
    /// The caller's private history. Omit only when staging a file before first enable.
    account_history: Option<Uuid>,
}

/// Stores a sealed file for the owner of a space. It is removed after a day unless a record names
/// it by then. The account's own space takes files before encryption is on.
#[utoipa::path(
    post, path = "/api/v1/sealed/spaces/{spaceId}/files", tag = "encryption",
    operation_id = "uploadSealedFile", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), UploadHistory),
    request_body(content = [u8], content_type = "application/octet-stream"),
    responses(
        (status = 201, body = DetailsResponse<IdDto>),
        (status = 400, description = "Not an encrypted file", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The caller only views the space", body = ErrorResponse),
        (status = 404, description = "No such space", body = ErrorResponse),
        (status = 409, description = "ENCRYPTION_OFF or SEALED_HISTORY_CHANGED", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "Attachment storage limit exceeded", body = ErrorResponse),
        (status = 429, description = "Too many uploads in progress", body = ErrorResponse),
        (status = 503, description = "Storage or encryption is not available", body = ErrorResponse)
    )
)]
async fn upload(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(space): ResourceId,
    query: Result<Query<UploadHistory>, QueryRejection>,
    request: Request,
) -> Result<Response, HttpError> {
    let encryption = &state.encryption;
    encryption.require_vault(caller.user_id).await?;
    let owner = if space == caller.user_id {
        space
    } else {
        encryption
            .service
            .space(caller.user_id, space, Role::Editor)
            .await?
            .owner
    };
    let Query(input) = query.map_err(|_| {
        DomainError::validation("Check the private history.").with_field("accountHistory")
    })?;
    let account = input.account_history.map(|history| ObservedAccount {
        id: caller.user_id,
        history,
    });
    if account.is_none() && space != caller.user_id {
        return Err(history_changed().into());
    }
    store(&state, account, space, owner, request, false).await
}

/// A sealed file that a record in one of the caller's spaces names.
#[utoipa::path(
    get, path = "/api/v1/sealed/files/{fileId}", tag = "encryption",
    operation_id = "downloadSealedFile", security(("bearerAuth" = [])),
    params(("fileId" = Uuid, Path)),
    responses(
        (status = 200, content(([u8] = "application/octet-stream"))),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "No such file", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn download(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<Response, HttpError> {
    let file = state.encryption.service.file(caller.user_id, id).await?;
    open(&state, file.owner, id, file.size).await
}

/// Stores a decrypted file while the account turns encryption off.
#[utoipa::path(
    post, path = "/api/v1/sealed/plain-files", tag = "encryption",
    operation_id = "uploadPlainFile", security(("bearerAuth" = [])),
    params(AccountHistory),
    request_body(content = [u8], content_type = "application/octet-stream"),
    responses(
        (status = 201, body = DetailsResponse<IdDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "ACCOUNT_NOT_ENCRYPTED or SEALED_HISTORY_CHANGED", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "Attachment storage limit exceeded", body = ErrorResponse),
        (status = 429, description = "Too many uploads in progress", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn upload_plain(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<AccountHistory>, QueryRejection>,
    request: Request,
) -> Result<Response, HttpError> {
    state
        .encryption
        .service
        .require_encrypted(caller.user_id)
        .await?;
    let account = observed(caller.user_id, query)?;
    store(
        &state,
        Some(account),
        caller.user_id,
        caller.user_id,
        request,
        true,
    )
    .await
}

/// A file that is not encrypted yet, for the device to seal.
#[utoipa::path(
    get, path = "/api/v1/sealed/plain-files/{fileId}", tag = "encryption",
    operation_id = "downloadPlainFile", security(("bearerAuth" = [])),
    params(("fileId" = Uuid, Path)),
    responses(
        (status = 200, content(([u8] = "application/octet-stream"))),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "No such file", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn download_plain(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<Response, HttpError> {
    let size = state
        .encryption
        .conversion
        .plain_file(caller.user_id, id)
        .await?
        .ok_or_else(|| DomainError::not_found("File", id.to_string()))?;
    open(&state, caller.user_id, id, size).await
}
