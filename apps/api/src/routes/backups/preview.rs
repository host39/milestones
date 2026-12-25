mod encrypted;

use std::fs::File;
use std::net::SocketAddr;
use std::time::Duration;

use axum::extract::{ConnectInfo, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::{Extension, Json};
use futures_util::StreamExt;
use milestones_backup::{self as backup, MAX_BYTES, PreviewError};
use milestones_contracts::{BackupPreviewDto, DetailsResponse, ErrorResponse};
use milestones_core::DomainError;
use milestones_database::repositories::PreparedMerge;
use milestones_middleware::{Caller, HttpError};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::admission::Work;
use crate::config::AppState;
use crate::routes::backups::exporter;
use crate::storage::backups::Exporter;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(preview))
        .routes(routes!(merge))
        .routes(routes!(replace))
        .merge(encrypted::router())
}

fn invalid(error: PreviewError) -> HttpError {
    let Some((status, code, message)) = error.explain() else {
        return DomainError::internal("api.backups.restore.stage.failed", "Backup staging failed")
            .into();
    };
    HttpError::Status {
        status: StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        code,
        message,
    }
}

fn write_error(error: std::io::Error) -> DomainError {
    DomainError::internal("api.backups.preview.write.failed", error)
}

async fn receive(exporter: &Exporter, request: Request) -> Result<File, HttpError> {
    let mime = request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !mime.is_some_and(|value| value.eq_ignore_ascii_case("application/zip")) {
        return Err(HttpError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: "UNSUPPORTED_MEDIA_TYPE",
            message: "Send the ZIP as application/zip.",
        });
    }
    if request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|length| length.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_BYTES)
    {
        return Err(invalid(PreviewError::Limit));
    }
    let (mut writer, reader) = exporter.scratch().await?;
    let mut remaining = MAX_BYTES;
    let mut stream = request.into_body().into_data_stream();
    while let Some(frame) = stream.next().await {
        let bytes = frame.map_err(|_| invalid(PreviewError::Archive))?;
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| invalid(PreviewError::Limit))?;
        writer.write_all(&bytes).await.map_err(write_error)?;
    }
    writer.flush().await.map_err(write_error)?;
    Ok(reader)
}

/// Validate an unencrypted ZIP for restore and return its counts. Nothing is imported.
#[utoipa::path(
    post, path = "/api/v1/backups/preview", tag = "backups", operation_id = "previewBackup",
    security(("bearerAuth" = [])),
    request_body(content = [u8], content_type = "application/zip"),
    responses(
        (status = 200, description = "Verified archive counts", body = DetailsResponse<BackupPreviewDto>),
        (status = 400, description = "Invalid backup or query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 408, description = "Upload timeout", body = ErrorResponse),
        (status = 413, description = "Backup exceeds size limits", body = ErrorResponse),
        (status = 415, description = "Expected application/zip", body = ErrorResponse),
        (status = 422, description = "Unsupported backup content", body = ErrorResponse),
        (status = 429, description = "Preview already in progress", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let exporter = exporter(&state, query)?;
    let input = plain(exporter, caller.user_id, request).await?;
    preflight(
        input,
        caller.user_id,
        exporter,
        state.config.attachment_max_bytes,
    )
    .await
}

/// Add an unencrypted backup without replacing any existing record.
/// Use the encrypted merge endpoint for binary age uploads.
/// Accepts goals, projects, saved views, tasks, subtasks, attachments, labels,
/// assignments, direct dependencies, manual view order, project fields,
/// their options, iterations, task values and planning activity. Full archives
/// retain deleted activity without restoring deleted content. Unsupported
/// populated collections reject the entire merge.
/// Maximum 100,000 rows and 64 MiB of uncompressed data.json.
/// Each file must respect the configured attachment size limit.
#[utoipa::path(
    post, path = "/api/v1/backups/merge", tag = "backups", operation_id = "mergeBackup",
    security(("bearerAuth" = [])),
    params(("reassign" = Option<String>, Query, description = "Only after confirmation, use foreign to assign new IDs to records reserved by another account. Imported projects are excluded from assistants.")),
    request_body(content = [u8], content_type = "application/zip"),
    responses(
        (status = 200, description = "Committed archive counts", body = DetailsResponse<BackupPreviewDto>),
        (status = 400, description = "Invalid backup or query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 408, description = "Upload timeout", body = ErrorResponse),
        (status = 409, description = "Overlapping record identities", body = ErrorResponse),
        (status = 413, description = "Merge exceeds size limits", body = ErrorResponse),
        (status = 415, description = "Expected application/zip", body = ErrorResponse),
        (status = 422, description = "Unsupported backup content or attachment storage limit exceeded", body = ErrorResponse),
        (status = 429, description = "Backup upload already in progress", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn merge(
    State(state): State<AppState>,
    caller: Caller,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let (exporter, mode) = merge_options(&state, query)?;
    let input = plain(exporter, caller.user_id, request).await?;
    apply(exporter, &state, caller, peer, input, mode).await
}

/// Replace the caller's planning workspace with a full account backup including files.
/// Preview first. Confirm the destination and type REPLACE before submitting the
/// quoted If-Match value "REPLACE-<replacementToken>". A new edit requires a new preview.
/// Account credentials remain unchanged. Sharing grants and progress samples are cleared.
#[utoipa::path(
    post, path = "/api/v1/backups/replace", tag = "backups", operation_id = "replaceBackup",
    security(("bearerAuth" = [])),
    params(("If-Match" = String, Header, description = "Quoted REPLACE- token returned by preview")),
    request_body(content = [u8], content_type = "application/zip"),
    responses(
        (status = 200, description = "Committed archive counts", body = DetailsResponse<BackupPreviewDto>),
        (status = 400, description = "Invalid backup or query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 408, description = "Upload timeout", body = ErrorResponse),
        (status = 409, description = "Stale preview or conflicting record IDs", body = ErrorResponse),
        (status = 413, description = "Restore exceeds size limits", body = ErrorResponse),
        (status = 415, description = "Expected application/zip", body = ErrorResponse),
        (status = 422, description = "Unsupported backup content or attachment storage limit exceeded", body = ErrorResponse),
        (status = 429, description = "Backup upload already in progress", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn replace(
    State(state): State<AppState>,
    caller: Caller,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let exporter = exporter(&state, query)?;
    let confirmation = confirmation(&request)?;
    let input = plain(exporter, caller.user_id, request).await?;
    apply(
        exporter,
        &state,
        caller,
        peer,
        input,
        Mode::Replace(confirmation),
    )
    .await
}

enum Mode {
    Merge,
    Transfer,
    Replace(String),
}

fn merge_options(state: &AppState, query: Option<String>) -> Result<(&Exporter, Mode), HttpError> {
    if query.as_deref() == Some("reassign=foreign") {
        return Ok((exporter(state, None)?, Mode::Transfer));
    }
    Ok((exporter(state, query)?, Mode::Merge))
}

struct Upload {
    file: File,
    permit: Work,
}

async fn preflight(
    input: Upload,
    owner: Uuid,
    exporter: &Exporter,
    file_limit: u64,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let (result, _permit) = verify(input, move |file| {
        let (counts, _) = backup::merge::plan(file, owner, |_, size| {
            if size > file_limit {
                return Err(PreviewError::Limit);
            }
            Ok(None)
        })?;
        Ok(counts)
    })
    .await?;
    let token = if result.full_digest.is_some() {
        fingerprint(
            &result,
            owner,
            exporter.repository.replacement_revision(owner).await?,
        )
    } else {
        None
    };
    Ok(summary(result, token))
}

// The digest in the verified full manifest covers every record and file
// checksum. Bind the precondition to this account and its current generation.
fn fingerprint(result: &backup::Preview, owner: Uuid, cursor: i64) -> Option<String> {
    let digest = result.full_digest.as_ref()?;
    let hash = Sha256::new()
        .chain_update(owner.as_bytes())
        .chain_update(cursor.to_be_bytes())
        .chain_update(digest.as_bytes())
        .chain_update(result.created_at.as_bytes())
        .finalize();
    Some(hex::encode(hash))
}

fn confirmation(request: &Request) -> Result<String, HttpError> {
    let mut headers = request
        .headers()
        .get_all(axum::http::header::IF_MATCH)
        .into_iter();
    let token = headers
        .next()
        .and_then(|header| header.to_str().ok())
        .and_then(|tag| tag.strip_prefix("\"REPLACE-"))
        .and_then(|tag| tag.strip_suffix('"'))
        .filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .filter(|_| headers.next().is_none());
    token.map(str::to_owned).ok_or(HttpError::Status {
        status: StatusCode::BAD_REQUEST,
        code: "REPLACE_CONFIRMATION_REQUIRED",
        message: "Preview a full backup and confirm replacement.",
    })
}

async fn plain(exporter: &Exporter, actor: Uuid, request: Request) -> Result<Upload, HttpError> {
    let turn = exporter.uploads.reserve(actor).await?;
    let file = upload(receive(exporter, request)).await?;
    let permit = exporter.uploads.start(turn).await;
    Ok(Upload { file, permit })
}

// Only validated uploads reach the transaction. The same plan, attachment
// staging, observed peer and conflict handling apply to both transport formats.
async fn apply(
    exporter: &Exporter,
    state: &AppState,
    caller: Caller,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    input: Upload,
    mode: Mode,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let config = &state.config;
    let (confirmation, transfer) = match mode {
        Mode::Merge => (None, false),
        Mode::Transfer => (None, true),
        Mode::Replace(token) => (Some(token), false),
    };
    let replacement = if confirmation.is_some() {
        Some(
            exporter
                .repository
                .replacement_revision(caller.user_id)
                .await?,
        )
    } else {
        None
    };
    let mut restore = exporter.restore(caller.user_id, config.attachment_max_bytes);
    let ((result, plan, restore), permit) = verify(input, move |file| {
        let (counts, plan) =
            backup::merge::plan(file, caller.user_id, |id, size| restore.stage(id, size))?;
        let prepared = match replacement {
            Some(cursor) => PreparedMerge::replacement(plan, cursor),
            None => PreparedMerge::from(plan),
        };
        Ok((counts, prepared, restore))
    })
    .await?;
    if let Some(cursor) = replacement {
        if result.full_digest.is_none() {
            return Err(HttpError::Status {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "FULL_BACKUP_REQUIRED",
                message: "Replacement requires a full account backup with attachments.",
            });
        }
        if fingerprint(&result, caller.user_id, cursor) != confirmation {
            return Err(replace_conflict());
        }
    }
    let (plan, _permit) = if transfer {
        let ids = exporter.repository.transfer_ids(&plan).await?;
        worker(permit, move || plan.transfer(ids).ok_or(PreviewError::Data)).await?
    } else {
        (plan, permit)
    };
    let peer = peer.map(|Extension(ConnectInfo(address))| address.ip());
    if !restore
        .apply(
            &exporter.repository,
            &plan,
            peer,
            config.attachment_owner_max_bytes,
        )
        .await?
    {
        if replacement.is_some() {
            return Err(replace_conflict());
        }
        return Err(HttpError::Status {
            status: StatusCode::CONFLICT,
            code: "BACKUP_CONFLICT",
            message: "The backup overlaps existing records. No records were imported.",
        });
    }
    Ok(summary(result, None))
}

fn replace_conflict() -> HttpError {
    HttpError::Status {
        status: StatusCode::CONFLICT,
        code: "BACKUP_REPLACE_CONFLICT",
        message: "The workspace or backup changed, or records conflict. Preview the backup again.",
    }
}

async fn verify<T: Send + 'static>(
    Upload { file, permit }: Upload,
    check: impl FnOnce(File) -> Result<T, PreviewError> + Send + 'static,
) -> Result<(T, Work), HttpError> {
    worker(permit, move || check(file)).await
}

async fn worker<T: Send + 'static>(
    permit: Work,
    check: impl FnOnce() -> Result<T, PreviewError> + Send + 'static,
) -> Result<(T, Work), HttpError> {
    tokio::task::spawn_blocking(move || {
        // Keep the slot through validation even after disconnection. A
        // cancelled handler drops the plan without starting a transaction.
        check().map(|value| (value, permit))
    })
    .await
    .map_err(|_| {
        DomainError::internal(
            "api.backups.preview.worker.failed",
            "Backup validation failed",
        )
    })?
    .map_err(invalid)
}

fn summary(
    result: backup::Preview,
    replacement_token: Option<String>,
) -> Json<DetailsResponse<BackupPreviewDto>> {
    Json(DetailsResponse {
        data: BackupPreviewDto {
            version: result.version,
            created_at: result.created_at,
            projects: result.projects,
            goals: result.goals,
            tasks: result.tasks,
            subtasks: result.subtasks,
            attachments: result.attachments,
            omissions: result.omissions,
            replacement_token,
            transfer_token: None,
        },
    })
}

async fn upload<T>(receive: impl Future<Output = Result<T, HttpError>>) -> Result<T, HttpError> {
    tokio::time::timeout(Duration::from_secs(300), receive)
        .await
        .map_err(|_| HttpError::Status {
            status: StatusCode::REQUEST_TIMEOUT,
            code: "UPLOAD_TIMEOUT",
            message: "The backup upload took too long.",
        })?
}
