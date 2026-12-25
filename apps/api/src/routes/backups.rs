mod preview;
mod protected;

use axum::body::Body;
use axum::extract::{ConnectInfo, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::http::header::{
    CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures_util::stream;
use milestones_contracts::{
    BackupDto, BackupPasswordRequest, BackupStatusDto, DetailsResponse, ErrorResponse,
    ExportRequest,
};
use milestones_core::{BackupProjects, DomainError};
use milestones_database::repositories::Backup;
use milestones_middleware::{Caller, HttpError, JsonBody};
use std::net::SocketAddr;
use tokio::io::AsyncReadExt;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::BrowserRequest;
use crate::config::AppState;
use crate::storage::backups::Exporter;
use milestones_planning::OWNER_HEADER;
use milestones_planning::input::{BackupId, record_id};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(enqueue))
        .routes(routes!(current))
        .routes(routes!(status))
        .routes(routes!(download, encrypted))
        .route_layer(from_fn(check_owner))
}

pub fn uploads() -> OpenApiRouter<AppState> {
    preview::router().route_layer(from_fn(check_owner))
}

// A different tab can switch the session cookie after Settings opens.
// RSAuth established the caller. The browser can only narrow that identity.
async fn check_owner(caller: Caller, request: Request, next: Next) -> Result<Response, HttpError> {
    if request.extensions().get::<BrowserRequest>().is_some()
        && !request
            .headers()
            .get_all(OWNER_HEADER)
            .iter()
            .eq([caller.user_id.to_string().as_str()])
    {
        return Err(HttpError::Status {
            status: StatusCode::PRECONDITION_FAILED,
            message: "The signed-in account has changed. Check your account and try again.",
            code: "ACCOUNT_CHANGED",
        });
    }
    Ok(next.run(request).await)
}

fn exporter(state: &AppState, query: Option<String>) -> Result<&Exporter, HttpError> {
    if query.is_some_and(|query| !query.is_empty()) {
        return Err(
            DomainError::validation("Remove query parameters from the backup request.").into(),
        );
    }
    state.backups.as_ref().ok_or(HttpError::Status {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: "Backup storage is unavailable.",
        code: "BACKUPS_UNAVAILABLE",
    })
}

fn backup(row: Backup) -> Result<BackupDto, HttpError> {
    let status = match row.state.as_str() {
        "queued" => BackupStatusDto::Queued,
        "running" => BackupStatusDto::Running,
        "ready" => BackupStatusDto::Ready,
        "failed" => BackupStatusDto::Failed,
        _ => {
            return Err(DomainError::internal(
                "api.backups.state.invalid",
                "Unknown backup status",
            )
            .into());
        }
    };
    Ok(BackupDto {
        id: row.id.to_string(),
        status,
        size_bytes: row.size_bytes.map(|size| size as u32),
        requested_at: row.requested_at,
        selected_projects: row.selected_projects,
        include_attachments: row.include_attachments,
        failure_reason: row.failure_reason,
    })
}

/// Queue an unencrypted ZIP of the account or a selection of projects.
/// Matching requests share one active export. Files are included by default.
#[utoipa::path(
    post, path = "/api/v1/backups", tag = "backups", operation_id = "createBackup",
    security(("bearerAuth" = [])), request_body = ExportRequest,
    responses(
        (status = 202, description = "Export accepted", body = DetailsResponse<BackupDto>, headers(("Location" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 409, description = "Another selection is already being exported", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn enqueue(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    JsonBody(request): JsonBody<ExportRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let projects = request
        .project_ids
        .map(|ids| {
            let ids = ids
                .iter()
                .take(BackupProjects::MAX + 1)
                .map(|id| record_id("projectIds", id))
                .collect::<Result<Vec<_>, _>>()?;
            BackupProjects::new(ids)
        })
        .transpose()?;
    let row = exporter(&state, query)?
        .repository
        .enqueue(
            caller.user_id,
            peer.map(|Extension(ConnectInfo(address))| address.ip()),
            projects.as_ref(),
            request.include_attachments.unwrap_or(true),
        )
        .await?
        .ok_or(HttpError::Status {
            status: StatusCode::CONFLICT,
            code: "BACKUP_IN_PROGRESS",
            message: "A backup with different options is already in progress.",
        })?;
    Ok((
        StatusCode::ACCEPTED,
        [(LOCATION, format!("/api/v1/backups/{}", row.id))],
        Json(DetailsResponse { data: backup(row)? }),
    ))
}

/// Return the caller's latest in-progress or ready export without starting one.
#[utoipa::path(
    get, path = "/api/v1/backups/current", tag = "backups", operation_id = "getCurrentBackup",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Current export or null when none is available", body = DetailsResponse<Option<BackupDto>>),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn current(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<Option<BackupDto>>>, HttpError> {
    let row = exporter(&state, query)?
        .repository
        .current(caller.user_id)
        .await?;
    Ok(Json(DetailsResponse {
        data: row.map(backup).transpose()?,
    }))
}

#[utoipa::path(
    get, path = "/api/v1/backups/{backupId}", tag = "backups", operation_id = "getBackup",
    security(("bearerAuth" = [])), params(("backupId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Export status", body = DetailsResponse<BackupDto>),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Backup not found", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn status(
    State(state): State<AppState>,
    caller: Caller,
    BackupId(id): BackupId,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<BackupDto>>, HttpError> {
    let row = exporter(&state, query)?
        .repository
        .get(caller.user_id, id)
        .await?;
    Ok(Json(DetailsResponse { data: backup(row)? }))
}

#[utoipa::path(
    get, path = "/api/v1/backups/{backupId}/download", tag = "backups", operation_id = "downloadBackup",
    security(("bearerAuth" = [])), params(("backupId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Unencrypted ZIP", body = [u8], content_type = "application/zip"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Backup not found", body = ErrorResponse),
        (status = 409, description = "Backup is not ready", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn download(
    State(state): State<AppState>,
    caller: Caller,
    BackupId(id): BackupId,
    RawQuery(query): RawQuery,
) -> Result<impl IntoResponse, HttpError> {
    let (row, size, file) = ready(exporter(&state, query)?, caller.user_id, id).await?;
    let bytes = stream::try_unfold(file, |mut file| async move {
        let mut buffer = Vec::with_capacity(64 * 1024);
        let count = file.read_buf(&mut buffer).await?;
        Ok::<_, std::io::Error>((count > 0).then_some((buffer, file)))
    });
    Ok((
        [
            (CONTENT_TYPE, "application/zip".to_owned()),
            (
                CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"milestones-backup-{}.zip\"",
                    row.date
                ),
            ),
            (CONTENT_LENGTH, size.to_string()),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        Body::from_stream(bytes),
    ))
}

async fn ready(
    exporter: &Exporter,
    owner: Uuid,
    id: Uuid,
) -> Result<(Backup, i64, tokio::fs::File), HttpError> {
    let row = exporter.repository.get(owner, id).await?;
    let (Some(artifact), Some(size)) = (row.artifact, row.size_bytes) else {
        return Err(HttpError::Status {
            status: StatusCode::CONFLICT,
            message: "The backup is not ready.",
            code: "BACKUP_NOT_READY",
        });
    };
    let file = match exporter.open(artifact, size).await {
        Ok(file) => file,
        Err(error) => {
            // A replacement may have retired the row and unlinked the file
            // between lookup and open. Keep actual storage failures distinct.
            exporter.repository.get(owner, id).await?;
            return Err(error.into());
        }
    };
    Ok((row, size, file))
}

/// Encrypt an existing ready ZIP for this download only. The server retains
/// its original ZIP. Losing the password makes the downloaded file unreadable.
#[utoipa::path(
    post, path = "/api/v1/backups/{backupId}/download", tag = "backups", operation_id = "downloadEncryptedBackup",
    security(("bearerAuth" = [])), params(("backupId" = String, Path, format = "uuid")),
    request_body = BackupPasswordRequest,
    responses(
        (status = 200, description = "Binary age file", body = [u8], content_type = "application/octet-stream"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Backup not found", body = ErrorResponse),
        (status = 409, description = "Backup is not ready", body = ErrorResponse),
        (status = 413, description = "Request body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 429, description = "Another encrypted backup operation is in progress", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn encrypted(
    State(state): State<AppState>,
    caller: Caller,
    BackupId(id): BackupId,
    RawQuery(query): RawQuery,
    JsonBody(input): JsonBody<BackupPasswordRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let password = protected::password(input.password)?;
    let exporter = exporter(&state, query)?;
    let (row, size, file) = ready(exporter, caller.user_id, id).await?;
    let turn = protected::DOWNLOADS.reserve(caller.user_id).await?;
    let slot = protected::DOWNLOADS.worker().await;
    let body = protected::download(file, size as u64, password, turn, slot).await?;
    Ok((
        [
            (CONTENT_TYPE, "application/octet-stream".to_owned()),
            (
                CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"milestones-backup-{}.zip.age\"",
                    row.date
                ),
            ),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        body,
    ))
}
