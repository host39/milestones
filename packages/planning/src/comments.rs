use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use jiff::Timestamp;
use milestones_contracts::{
    CreateTaskCommentRequest, DetailsResponse, ErrorResponse, ListResponse, TaskCommentDto,
};
use milestones_core::{Access, CommentScope, DomainError, TaskComment};
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::Planning;
use crate::access::{CanEdit, CanView};
use crate::check_expected_owner;
use crate::input::{CommentId, Page, TaskIds};

pub fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new()
        .routes(routes!(list, post))
        .routes(routes!(delete))
        .route_layer(from_fn(check_expected_owner))
}

fn scope(access: Access, ids: TaskIds) -> CommentScope {
    CommentScope {
        owner: access.owner,
        project: ids.project_id,
        task: ids.task_id,
    }
}

fn dto(item: TaskComment, author_name: Option<String>) -> TaskCommentDto {
    TaskCommentDto {
        id: item.id.to_string(),
        author_id: item.author.to_string(),
        author_name,
        body: item.body,
        created_at: item.created_at.to_string(),
    }
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/comments", tag = "tasks",
    operation_id = "listTaskComments",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Task comments in newest-first order", body = ListResponse<TaskCommentDto>),
        (status = 400, description = "Invalid IDs or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    ids: TaskIds,
    CanView(access): CanView,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<TaskCommentDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let comments = state
        .work
        .list_comments(scope(access, ids), page.options()?)
        .await?;
    let names = state
        .people
        .names(comments.items.iter().map(|item| item.author))
        .await?;
    let items = comments
        .items
        .into_iter()
        .map(|item| {
            let name = names.get(&item.author).cloned();
            dto(item, name)
        })
        .collect();
    Ok(Json(ListResponse {
        items,
        total: comments.total,
    }))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/comments", tag = "tasks",
    operation_id = "createTaskComment",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    request_body = CreateTaskCommentRequest,
    responses(
        (status = 201, description = "Comment posted", body = DetailsResponse<TaskCommentDto>),
        (status = 400, description = "Invalid IDs or comment", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse)
    )
)]
async fn post(
    State(state): State<Planning>,
    ids: TaskIds,
    CanEdit(access): CanEdit,
    JsonBody(input): JsonBody<CreateTaskCommentRequest>,
) -> Result<(StatusCode, Json<DetailsResponse<TaskCommentDto>>), HttpError> {
    let mut names = state.people.names([access.actor]).await?;
    let item = state
        .work
        .post_comment(
            scope(access, ids),
            access.actor,
            input.body,
            Timestamp::now(),
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(DetailsResponse {
            data: dto(item, names.remove(&access.actor)),
        }),
    ))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}/comments/{commentId}", tag = "tasks",
    operation_id = "deleteTaskComment",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), ("commentId" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Comment deleted"),
        (status = 400, description = "Invalid IDs", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Project owner or author with edit access required", body = ErrorResponse),
        (status = 404, description = "Task or comment unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<Planning>,
    ids: TaskIds,
    CommentId(id): CommentId,
    CanEdit(access): CanEdit,
) -> Result<StatusCode, HttpError> {
    state
        .work
        .delete_comment(scope(access, ids), access.actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
