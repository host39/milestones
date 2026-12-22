//! Names and sizes of files. Uploads and downloads are not here: a server streams the files from its
//! storage, and a device encrypts them first.

use std::sync::Arc;

use async_trait::async_trait;
use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    AttachmentDto, DetailsResponse, ErrorResponse, ListResponse, PatchAttachmentRequest,
};
use milestones_core::{Attachment, AttachmentScope, AttachmentService, DomainError, WorkParent};
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::Planning;
use crate::access::{CanEdit, CanView};
use crate::input::{AttachmentId, IfMatch, Page, ResourceId, SubtaskIds, TaskIds};

/// Where the files are.
#[async_trait]
pub trait Files: Send + Sync {
    /// Removes the file of a deleted attachment, or leaves it for a later cleanup.
    async fn remove(&self, owner: Uuid, file: Uuid);
}

/// Attachments and their files.
#[derive(Clone)]
pub struct Attachments {
    pub service: Arc<AttachmentService>,
    pub files: Arc<dyn Files>,
}

pub fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new()
        .routes(routes!(list_goal))
        .routes(routes!(rename_goal, delete_goal))
        .routes(routes!(list_task))
        .routes(routes!(rename_task, delete_task))
        .routes(routes!(list_subtask))
        .routes(routes!(rename_subtask, delete_subtask))
}

impl Planning {
    pub fn attachments(&self) -> Result<&Attachments, HttpError> {
        self.attachments.as_ref().ok_or(HttpError::Status {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: "Attachment storage is unavailable.",
            code: "ATTACHMENTS_UNAVAILABLE",
        })
    }
}

pub fn validate_name(name: &str) -> Result<(), HttpError> {
    Attachment::validate_upload_name(name).map_err(|error| error.with_field("fileName"))?;
    Ok(())
}

fn dto(scope: AttachmentScope, item: &Attachment) -> AttachmentDto {
    let record = item.record();
    let (goal_id, project_id, task_id, subtask_id) = match scope {
        AttachmentScope::Goal(id) => (Some(id), None, None, None),
        AttachmentScope::Work(work) => {
            let parent = work.parent.task_id();
            (
                None,
                Some(work.parent.project_id()),
                Some(parent.unwrap_or(work.item_id)),
                parent.map(|_| work.item_id),
            )
        }
    };
    AttachmentDto {
        id: item.id().to_string(),
        goal_id: goal_id.map(|id| id.to_string()),
        project_id: project_id.map(|id| id.to_string()),
        task_id: task_id.map(|id| id.to_string()),
        subtask_id: subtask_id.map(|id| id.to_string()),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
        media_type: item.media_type().to_owned(),
        file_name: item.file_name().to_owned(),
        byte_size: item.byte_size(),
    }
}

/// The answer to an upload.
pub fn created(scope: AttachmentScope, item: &Attachment) -> impl IntoResponse {
    let data = dto(scope, item);
    let target = match scope {
        AttachmentScope::Goal(id) => format!("/api/v1/goals/{id}"),
        AttachmentScope::Work(work) => match work.parent {
            WorkParent::Project(project) => {
                format!("/api/v1/projects/{project}/tasks/{}", work.item_id)
            }
            WorkParent::Task {
                project_id,
                task_id,
            } => format!(
                "/api/v1/projects/{project_id}/tasks/{task_id}/subtasks/{}",
                work.item_id
            ),
        },
    };
    let location = format!("{target}/attachments/{}", data.id);
    let etag = format!("\"{}\"", data.revision);
    (
        StatusCode::CREATED,
        [(LOCATION, location), (ETAG, etag)],
        Json(DetailsResponse { data }),
    )
}

// All attachment routes share the same lifecycle and differ only in the parent path.
macro_rules! attachment_routes {
    ($ids:ident, $scope:expr, $collection:literal, $item:literal,
     $list:ident, $rename:ident, $delete:ident,
     $($param:literal),+) => {
        #[utoipa::path(
            get, path = $collection, tag = "attachments", security(("bearerAuth" = [])),
            params($(($param = String, Path, format = "uuid"),)+ Page),
            responses(
                (status = 200, description = "Attachment metadata ordered by ID", body = ListResponse<AttachmentDto>),
                (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
                (status = 403, description = "Account pending approval", body = ErrorResponse),
                (status = 404, description = "Attachment parent not found", body = ErrorResponse),
                (status = 500, description = "Server error", body = ErrorResponse),
                (status = 503, description = "Storage disabled", body = ErrorResponse)
            )
        )]
        async fn $list(
            State(state): State<Planning>,
            ids: $ids,
            CanView(access): CanView,
            query: Result<Query<Page>, QueryRejection>,
        ) -> Result<Json<ListResponse<AttachmentDto>>, HttpError> {
            let Query(page) = query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
            let scope = ($scope)(ids);
            let page = state.attachments()?.service.list(access.owner, scope, page.options()?).await?;
            Ok(Json(ListResponse {
                items: page.items.iter().map(|item| dto(scope, item)).collect(),
                total: page.total,
            }))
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
            State(state): State<Planning>,
            ids: $ids,
            CanEdit(access): CanEdit,
            AttachmentId(id): AttachmentId,
            condition: IfMatch,
            JsonBody(input): JsonBody<PatchAttachmentRequest>,
        ) -> Result<impl IntoResponse, HttpError> {
            let scope = ($scope)(ids);
            let edit = condition.edit_in(access, id);
            validate_name(&input.file_name)?;
            let item = state.attachments()?.service.rename(scope, edit, input.file_name).await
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
            State(state): State<Planning>,
            ids: $ids,
            CanEdit(access): CanEdit,
            AttachmentId(id): AttachmentId,
            condition: IfMatch,
        ) -> Result<StatusCode, HttpError> {
            let attachments = state.attachments()?;
            let file_id = attachments.service.delete(($scope)(ids), condition.edit_in(access, id)).await?;
            attachments.files.remove(access.owner, file_id).await;
            Ok(StatusCode::NO_CONTENT)
        }
    };
}

attachment_routes!(
    ResourceId,
    |ResourceId(id)| AttachmentScope::Goal(id),
    "/api/v1/goals/{goalId}/attachments",
    "/api/v1/goals/{goalId}/attachments/{attachmentId}",
    list_goal,
    rename_goal,
    delete_goal,
    "goalId"
);

attachment_routes!(
    TaskIds,
    |ids: TaskIds| AttachmentScope::Work(ids.scope()),
    "/api/v1/projects/{projectId}/tasks/{taskId}/attachments",
    "/api/v1/projects/{projectId}/tasks/{taskId}/attachments/{attachmentId}",
    list_task,
    rename_task,
    delete_task,
    "projectId",
    "taskId"
);

attachment_routes!(
    SubtaskIds,
    |ids: SubtaskIds| AttachmentScope::Work(ids.scope()),
    "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/attachments",
    "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/attachments/{attachmentId}",
    list_subtask,
    rename_subtask,
    delete_subtask,
    "projectId",
    "taskId",
    "subtaskId"
);
