mod preview;
pub(super) mod upload;

use axum::body::Body;
use axum::extract::{Query, Request, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{
    CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use milestones_contracts::{
    AttachmentDto, DetailsResponse, ErrorResponse, attachment::UploadAttachment,
};
use milestones_core::{AttachmentScope, AttachmentService, DomainError};
use milestones_middleware::HttpError;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::LocalAttachments;
use crate::config::AppState;
use crate::routes::attachments::upload::upload;
use milestones_planning::access::{CanEdit, CanView};
use milestones_planning::input::{AttachmentId, ResourceId, SubtaskIds, TaskIds};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(upload_goal))
        .routes(routes!(download_goal))
        .routes(routes!(upload_task))
        .routes(routes!(download_task))
        .routes(routes!(upload_subtask))
        .routes(routes!(download_subtask))
}

pub(super) fn storage(
    state: &AppState,
) -> Result<(&LocalAttachments, AttachmentService), HttpError> {
    let storage = state.attachments.as_deref().ok_or(HttpError::Status {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: "Attachment storage is unavailable.",
        code: "ATTACHMENTS_UNAVAILABLE",
    })?;
    Ok((
        storage,
        storage.metadata(state.config.attachment_owner_max_bytes),
    ))
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct Download {
    /// Return a PNG thumbnail of a JPEG or PNG file, up to 320 pixels per side.
    #[serde(default)]
    #[param(default = false)]
    thumbnail: bool,
}

pub(super) fn body(file: File) -> Body {
    Body::from_stream(stream::try_unfold(file, |mut file| async move {
        let mut buffer = Vec::with_capacity(64 * 1024);
        let count = file.read_buf(&mut buffer).await?;
        Ok::<_, std::io::Error>((count > 0).then_some((buffer, file)))
    }))
}

async fn download(
    state: AppState,
    owner: Uuid,
    scope: AttachmentScope,
    id: Uuid,
    options: Download,
) -> Result<Response, HttpError> {
    let (storage, metadata) = storage(&state)?;
    let item = metadata.get(owner, scope, id).await?;
    let file = storage.read(&item).await?;
    if options.thumbnail {
        return preview::response(file, item.byte_size()).await;
    }
    let name = utf8_percent_encode(item.file_name(), NON_ALPHANUMERIC);
    Ok((
        [
            (CONTENT_TYPE, "application/octet-stream".to_owned()),
            (
                CONTENT_DISPOSITION,
                format!("attachment; filename=\"download\"; filename*=UTF-8''{name}"),
            ),
            (CONTENT_LENGTH, item.byte_size().to_string()),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (ETAG, format!("\"{}\"", item.record().revision())),
        ],
        body(file),
    )
        .into_response())
}

// All attachment routes share the same lifecycle and differ only in the parent path.
macro_rules! attachment_routes {
    ($ids:ident, $scope:expr, $collection:literal, $item:literal,
     $upload:ident, $download:ident,
     $($param:literal),+) => {
        #[utoipa::path(
            post, path = $collection, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+
                ("Upload-Length" = Option<u64>, Header, description = "Total file bytes for a chunked upload"),
                ("Upload-Offset" = Option<u64>, Header, description = "Starting byte offset of this chunk, initially zero"),
                ("Upload-Id" = Option<Uuid>, Header, description = "Session ID returned for subsequent chunks")),
            request_body(content = UploadAttachment, content_type = "multipart/form-data"),
            responses(
                (status = 201, description = "File uploaded", body = DetailsResponse<AttachmentDto>, headers(("Location" = String), ("ETag" = String))),
                (status = 204, description = "Chunk accepted", headers(("Upload-Id" = String), ("Upload-Offset" = u64))),
                (status = 408, description = "Chunk timed out", body = ErrorResponse),
                (status = 409, description = "Chunk offset or metadata mismatch", body = ErrorResponse),
                (status = 429, description = "Too many pending uploads", body = ErrorResponse),
                (status = 400, description = "Invalid ID or multipart upload", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Attachment parent not found", body = ErrorResponse),
                (status = 413, description = "Upload too large", body = ErrorResponse),
                (status = 415, description = "Multipart form required", body = ErrorResponse),
                (status = 422, description = "Attachment storage limit exceeded", body = ErrorResponse),
                (status = 429, description = "Too many uploads in progress", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $upload(
            State(state): State<AppState>,
            ids: $ids,
            CanEdit(access): CanEdit,
            request: Request,
        ) -> Result<impl IntoResponse, HttpError> {
            upload(&state, access, ($scope)(ids), request).await
        }

        #[utoipa::path(
            get, path = $item, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+ ("attachmentId" = String, Path, format = "uuid"), Download),
            responses(
                (status = 200, description = "Original download or PNG thumbnail", content(([u8] = "application/octet-stream"), ([u8] = "image/png")),
                    headers(("ETag" = String), ("Content-Disposition" = String), ("Content-Length" = String), ("X-Content-Type-Options" = String))),
                (status = 400, description = "Invalid ID", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Attachment not found", body = ErrorResponse),
                (status = 415, description = "Cannot safely preview this file", body = ErrorResponse),
                (status = 429, description = "Thumbnail workers busy", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $download(
            State(state): State<AppState>,
            ids: $ids,
            CanView(access): CanView,
            AttachmentId(id): AttachmentId,
            query: Result<Query<Download>, QueryRejection>,
        ) -> Result<impl IntoResponse, HttpError> {
            let Query(options) = query.map_err(|_| DomainError::validation("Use true or false for thumbnail."))?;
            download(state, access.owner, ($scope)(ids), id, options).await
        }

    };
}

attachment_routes!(
    ResourceId,
    |ResourceId(id)| AttachmentScope::Goal(id),
    "/api/v1/goals/{goalId}/attachments",
    "/api/v1/goals/{goalId}/attachments/{attachmentId}",
    upload_goal,
    download_goal,
    "goalId"
);

attachment_routes!(
    TaskIds,
    |ids: TaskIds| AttachmentScope::Work(ids.scope()),
    "/api/v1/projects/{projectId}/tasks/{taskId}/attachments",
    "/api/v1/projects/{projectId}/tasks/{taskId}/attachments/{attachmentId}",
    upload_task,
    download_task,
    "projectId",
    "taskId"
);

attachment_routes!(
    SubtaskIds,
    |ids: SubtaskIds| AttachmentScope::Work(ids.scope()),
    "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/attachments",
    "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/attachments/{attachmentId}",
    upload_subtask,
    download_subtask,
    "projectId",
    "taskId",
    "subtaskId"
);
