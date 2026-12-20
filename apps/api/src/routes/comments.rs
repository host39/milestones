use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::{Extension, Json};
use jiff::Timestamp;
use milestones_contracts::{
    CreateTaskCommentRequest, DetailsResponse, ErrorResponse, ListResponse, TaskCommentDto,
};
use milestones_core::{CommentAccess, CommentScope, DomainError, TaskComment};
use milestones_middleware::{Caller, HttpError, JsonBody, ShareRecipients};
use rsauth::RsAuth;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::check_expected_owner;
use crate::routes::input::{Page, TaskIds};

pub fn router(auth: &RsAuth) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(owned_list, owned_post))
        .routes(routes!(shared_list, shared_post))
        .route_layer(Extension(ShareRecipients::new(auth)))
        .route_layer(from_fn(check_expected_owner))
}

fn scope(caller: Caller, ids: TaskIds, access: CommentAccess) -> CommentScope {
    CommentScope {
        actor: caller.user_id,
        project: ids.project_id,
        task: ids.task_id,
        access,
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
async fn owned_list(
    State(state): State<AppState>,
    Extension(authors): Extension<ShareRecipients>,
    caller: Caller,
    ids: TaskIds,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<TaskCommentDto>>, HttpError> {
    list(
        &state,
        &authors,
        scope(caller, ids, CommentAccess::Owner),
        page,
    )
    .await
}

#[utoipa::path(
    get, path = "/api/v1/shared-projects/{projectId}/tasks/{taskId}/comments", tag = "tasks",
    operation_id = "listSharedTaskComments",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Comments visible to a task reader", body = ListResponse<TaskCommentDto>),
        (status = 400, description = "Invalid IDs or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable or read access missing", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn shared_list(
    State(state): State<AppState>,
    Extension(authors): Extension<ShareRecipients>,
    caller: Caller,
    ids: TaskIds,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<TaskCommentDto>>, HttpError> {
    list(
        &state,
        &authors,
        scope(caller, ids, CommentAccess::Shared),
        page,
    )
    .await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/comments", tag = "tasks",
    operation_id = "createTaskComment",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    request_body = CreateTaskCommentRequest,
    responses(
        (status = 201, description = "Comment posted by the task owner", body = DetailsResponse<TaskCommentDto>),
        (status = 400, description = "Invalid IDs or comment", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse)
    )
)]
async fn owned_post(
    State(state): State<AppState>,
    Extension(authors): Extension<ShareRecipients>,
    caller: Caller,
    ids: TaskIds,
    JsonBody(input): JsonBody<CreateTaskCommentRequest>,
) -> Result<(StatusCode, Json<DetailsResponse<TaskCommentDto>>), HttpError> {
    post(
        &state,
        &authors,
        scope(caller, ids, CommentAccess::Owner),
        input,
    )
    .await
}

#[utoipa::path(
    post, path = "/api/v1/shared-projects/{projectId}/tasks/{taskId}/comments", tag = "tasks",
    operation_id = "createSharedTaskComment",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    request_body = CreateTaskCommentRequest,
    responses(
        (status = 201, description = "Comment posted by a project writer", body = DetailsResponse<TaskCommentDto>),
        (status = 400, description = "Invalid IDs or comment", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable or write access missing", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse)
    )
)]
async fn shared_post(
    State(state): State<AppState>,
    Extension(authors): Extension<ShareRecipients>,
    caller: Caller,
    ids: TaskIds,
    JsonBody(input): JsonBody<CreateTaskCommentRequest>,
) -> Result<(StatusCode, Json<DetailsResponse<TaskCommentDto>>), HttpError> {
    post(
        &state,
        &authors,
        scope(caller, ids, CommentAccess::Shared),
        input,
    )
    .await
}

async fn list(
    state: &AppState,
    authors: &ShareRecipients,
    scope: CommentScope,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<TaskCommentDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let comments = state.work.list_comments(scope, page.options()?).await?;
    let mut ids = comments
        .items
        .iter()
        .map(|item| item.author)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids.dedup();
    let names = authors.comment_author_names(&ids).await?;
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

async fn post(
    state: &AppState,
    authors: &ShareRecipients,
    scope: CommentScope,
    input: CreateTaskCommentRequest,
) -> Result<(StatusCode, Json<DetailsResponse<TaskCommentDto>>), HttpError> {
    let mut names = authors.comment_author_names(&[scope.actor]).await?;
    let item = state
        .work
        .post_comment(scope, input.body, Timestamp::now())
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(DetailsResponse {
            data: dto(item, names.remove(&scope.actor)),
        }),
    ))
}
