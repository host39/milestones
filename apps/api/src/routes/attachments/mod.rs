mod upload;

use axum::Json;
use axum::body::Body;
use axum::extract::{Query, Request, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{
    CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG, LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::IntoResponse;
use futures_util::stream;
use milestones_contracts::{
    AttachmentDto, DetailsResponse, ErrorResponse, ListResponse, PatchAttachmentRequest,
    attachment::UploadAttachment,
};
use milestones_core::{Attachment, DomainError, WorkScope};
use milestones_middleware::{Caller, HttpError, JsonBody};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::io::AsyncReadExt;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::LocalAttachments;
use crate::config::AppState;
use crate::routes::attachments::upload::upload;
use crate::routes::input::{AttachmentId, IfMatch, Page, SubtaskIds, TaskIds};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_task, upload_task))
        .routes(routes!(download_task, rename_task, delete_task))
        .routes(routes!(list_subtask, upload_subtask))
        .routes(routes!(download_subtask, rename_subtask, delete_subtask))
}

fn storage(state: &AppState) -> Result<&LocalAttachments, HttpError> {
    state.attachments.as_deref().ok_or(HttpError::Status {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: "Attachment storage is unavailable.",
        code: "ATTACHMENTS_UNAVAILABLE",
    })
}

fn validate_name(name: &str) -> Result<(), HttpError> {
    Attachment::validate_name(name).map_err(|error| error.with_field("fileName"))?;
    let bidi = |c| matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    if name.len() > 255 || name.chars().any(bidi) {
        return Err(DomainError::validation(
            "Enter a file name of up to 255 bytes without directional controls.",
        )
        .with_field("fileName")
        .into());
    }
    Ok(())
}

fn dto(scope: WorkScope, item: &Attachment) -> AttachmentDto {
    let record = item.record();
    let parent_task = scope.parent.task_id();
    AttachmentDto {
        id: item.id().to_string(),
        project_id: scope.parent.project_id().to_string(),
        task_id: parent_task.unwrap_or(scope.item_id).to_string(),
        subtask_id: parent_task.map(|_| scope.item_id.to_string()),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
        media_type: item.media_type().to_owned(),
        file_name: item.file_name().to_owned(),
        byte_size: item.byte_size(),
    }
}

fn created(data: AttachmentDto) -> impl IntoResponse {
    let task = format!(
        "/api/v1/projects/{}/tasks/{}",
        data.project_id, data.task_id
    );
    let target = match &data.subtask_id {
        Some(id) => format!("{task}/subtasks/{id}"),
        None => task,
    };
    let location = format!("{target}/attachments/{}", data.id);
    let etag = format!("\"{}\"", data.revision);
    (
        StatusCode::CREATED,
        [(LOCATION, location), (ETAG, etag)],
        Json(DetailsResponse { data }),
    )
}

async fn download(
    state: AppState,
    owner: Uuid,
    scope: WorkScope,
    id: Uuid,
) -> Result<impl IntoResponse, HttpError> {
    let storage = storage(&state)?;
    let item = storage.metadata.get(owner, scope, id).await?;
    let file = storage.read(&item).await?;
    let bytes = stream::try_unfold(file, |mut file| async move {
        let mut buffer = Vec::with_capacity(64 * 1024);
        let count = file.read_buf(&mut buffer).await?;
        Ok::<_, std::io::Error>((count > 0).then_some((buffer, file)))
    });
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
        Body::from_stream(bytes),
    ))
}

// Task and subtask routes differ only in the WorkScope extractor and OpenAPI paths.
macro_rules! attachment_routes {
    ($ids:ident, $collection:literal, $item:literal,
     $list:ident, $upload:ident, $download:ident, $rename:ident, $delete:ident,
     $($param:literal),+) => {
        #[utoipa::path(
            get, path = $collection, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+ Page),
            responses(
                (status = 200, description = "Attachment metadata ordered by ID", body = ListResponse<AttachmentDto>),
                (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Work item not found", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $list(
            State(state): State<AppState>,
            caller: Caller,
            ids: $ids,
            query: Result<Query<Page>, QueryRejection>,
        ) -> Result<Json<ListResponse<AttachmentDto>>, HttpError> {
            let Query(page) = query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
            let scope = ids.scope();
            let page = storage(&state)?.metadata.list(caller.user_id, scope, page.options()?).await?;
            Ok(Json(ListResponse {
                items: page.items.iter().map(|item| dto(scope, item)).collect(),
                total: page.total,
            }))
        }

        #[utoipa::path(
            post, path = $collection, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid")),+),
            request_body(content = UploadAttachment, content_type = "multipart/form-data"),
            responses(
                (status = 201, description = "File uploaded", body = DetailsResponse<AttachmentDto>, headers(("Location" = String), ("ETag" = String))),
                (status = 400, description = "Invalid ID or multipart upload", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Work item not found", body = ErrorResponse),
                (status = 413, description = "Upload too large", body = ErrorResponse),
                (status = 415, description = "Multipart form required", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $upload(
            State(state): State<AppState>,
            caller: Caller,
            ids: $ids,
            request: Request,
        ) -> Result<impl IntoResponse, HttpError> {
            let scope = ids.scope();
            let item = upload(&state, caller.user_id, scope, request).await?;
            Ok(created(dto(scope, &item)))
        }

        #[utoipa::path(
            get, path = $item, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+ ("attachmentId" = String, Path, format = "uuid")),
            responses(
                (status = 200, description = "Download the original bytes", body = [u8], content_type = "application/octet-stream",
                    headers(("ETag" = String), ("Content-Disposition" = String), ("Content-Length" = String), ("X-Content-Type-Options" = String))),
                (status = 400, description = "Invalid ID", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Attachment not found", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $download(
            State(state): State<AppState>,
            caller: Caller,
            ids: $ids,
            AttachmentId(id): AttachmentId,
        ) -> Result<impl IntoResponse, HttpError> {
            download(state, caller.user_id, ids.scope(), id).await
        }

        #[utoipa::path(
            patch, path = $item, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+
                ("attachmentId" = String, Path, format = "uuid"),
                ("If-Match" = String, Header, description = "One strong quoted attachment revision")),
            request_body = PatchAttachmentRequest,
            responses(
                (status = 200, description = "Updated file name", body = DetailsResponse<AttachmentDto>, headers(("ETag" = String))),
                (status = 400, description = "Invalid ID, file name or If-Match", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Attachment not found", body = ErrorResponse),
                (status = 412, description = "Stale revision", body = ErrorResponse),
                (status = 413, description = "Request too large", body = ErrorResponse),
                (status = 415, description = "JSON required", body = ErrorResponse),
                (status = 428, description = "If-Match required", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $rename(
            State(state): State<AppState>,
            caller: Caller,
            ids: $ids,
            AttachmentId(id): AttachmentId,
            condition: IfMatch,
            JsonBody(input): JsonBody<PatchAttachmentRequest>,
        ) -> Result<impl IntoResponse, HttpError> {
            let scope = ids.scope();
            let edit = condition.edit(caller.user_id, id);
            validate_name(&input.file_name)?;
            let item = storage(&state)?.metadata.rename(scope, edit, input.file_name).await
                .map_err(|error| error.with_field("fileName"))?;
            let data = dto(scope, &item);
            let etag = format!("\"{}\"", data.revision);
            Ok(([(ETAG, etag)], Json(DetailsResponse { data })))
        }

        #[utoipa::path(
            delete, path = $item, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+
                ("attachmentId" = String, Path, format = "uuid"),
                ("If-Match" = String, Header, description = "One strong quoted attachment revision")),
            responses(
                (status = 204, description = "Attachment deleted"),
                (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Attachment not found", body = ErrorResponse),
                (status = 412, description = "Stale revision", body = ErrorResponse),
                (status = 428, description = "If-Match required", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $delete(
            State(state): State<AppState>,
            caller: Caller,
            ids: $ids,
            AttachmentId(id): AttachmentId,
            condition: IfMatch,
        ) -> Result<StatusCode, HttpError> {
            let storage = storage(&state)?;
            storage.metadata.delete(ids.scope(), condition.edit(caller.user_id, id)).await?;
            storage.remove(caller.user_id, id).await;
            Ok(StatusCode::NO_CONTENT)
        }
    };
}

attachment_routes!(
    TaskIds,
    "/api/v1/projects/{projectId}/tasks/{taskId}/attachments",
    "/api/v1/projects/{projectId}/tasks/{taskId}/attachments/{attachmentId}",
    list_task,
    upload_task,
    download_task,
    rename_task,
    delete_task,
    "projectId",
    "taskId"
);

attachment_routes!(
    SubtaskIds,
    "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/attachments",
    "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/attachments/{attachmentId}",
    list_subtask,
    upload_subtask,
    download_subtask,
    rename_subtask,
    delete_subtask,
    "projectId",
    "taskId",
    "subtaskId"
);
