use std::fs::File;
use std::time::Duration;

use axum::Json;
use axum::extract::{RawQuery, Request, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use futures_util::StreamExt;
use milestones_contracts::{BackupPreviewDto, DetailsResponse, ErrorResponse};
use milestones_core::DomainError;
use milestones_middleware::{Caller, HttpError};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::backup::{self, MAX_BYTES, PreviewError};
use crate::config::AppState;
use crate::routes::backups::exporter;
use crate::storage::backups::Exporter;

static PREVIEW: Semaphore = Semaphore::const_new(1);

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(preview))
}

fn invalid(error: PreviewError) -> HttpError {
    let (code, message) = match error {
        PreviewError::Archive => (
            "INVALID_ARCHIVE",
            "Send an unencrypted Milestones ZIP backup.",
        ),
        PreviewError::Manifest => (
            "INVALID_MANIFEST",
            "The backup manifest is missing or invalid.",
        ),
        PreviewError::Version => (
            "UNSUPPORTED_BACKUP_VERSION",
            "This backup version is not supported.",
        ),
        PreviewError::Integrity => (
            "BACKUP_INTEGRITY",
            "A backup file is incomplete or its checksum does not match.",
        ),
        PreviewError::Data => (
            "INVALID_BACKUP_DATA",
            "The backup records do not match the expected format or counts.",
        ),
        PreviewError::Limit => {
            return HttpError::Status {
                status: StatusCode::PAYLOAD_TOO_LARGE,
                code: "PAYLOAD_TOO_LARGE",
                message: "The backup exceeds the preview limits.",
            };
        }
    };
    HttpError::Status {
        status: StatusCode::BAD_REQUEST,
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

/// Verify an unencrypted ZIP and return its counts. Nothing is imported.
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
        (status = 429, description = "Preview already in progress", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn preview(
    State(state): State<AppState>,
    _caller: Caller,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let exporter = exporter(&state, query)?;
    let permit = PREVIEW.try_acquire().map_err(|_| HttpError::Status {
        status: StatusCode::TOO_MANY_REQUESTS,
        code: "PREVIEW_BUSY",
        message: "A backup preview is already in progress. Try again later.",
    })?;
    let file = tokio::time::timeout(Duration::from_secs(300), receive(exporter, request))
        .await
        .map_err(|_| HttpError::Status {
            status: StatusCode::REQUEST_TIMEOUT,
            code: "UPLOAD_TIMEOUT",
            message: "The backup upload took too long.",
        })??;
    let result = tokio::task::spawn_blocking(move || {
        // The worker keeps the slot even if the client disconnects.
        let _permit = permit;
        backup::preview(file)
    })
    .await
    .map_err(|error| DomainError::internal("api.backups.preview.worker.failed", error))?
    .map_err(invalid)?;
    Ok(Json(DetailsResponse {
        data: BackupPreviewDto {
            version: result.version,
            created_at: result.created_at,
            projects: result.projects,
            goals: result.goals,
            tasks: result.tasks,
            subtasks: result.subtasks,
            attachments: result.attachments,
        },
    }))
}
