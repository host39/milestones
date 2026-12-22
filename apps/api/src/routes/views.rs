use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    BoardSwimlaneDto, CreateViewRequest, DetailsResponse, ErrorResponse, ListResponse,
    PatchViewRequest, SortDirectionDto, TableGroupingDto, TaskSortDto, TaskSortFieldDto, ViewDto,
    ViewLayoutDto,
};
use milestones_core::{
    BoardSwimlane, DomainError, DomainResult, NewView, ProjectView, SortDirection, TableGrouping,
    TaskSort, TaskSortField, ViewChange, ViewLayout, ViewPatch, ViewSort,
};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::access::CanView;
use crate::routes::input::{IfMatch, Page, ResourceId, ViewIds, ViewMovePath, record_id};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, patch, delete))
        .routes(routes!(duplicate))
        .routes(routes!(move_tab))
}

pub(crate) fn layout(value: ViewLayoutDto) -> ViewLayout {
    match value {
        ViewLayoutDto::Table => ViewLayout::Table,
        ViewLayoutDto::Board => ViewLayout::Board,
        ViewLayoutDto::Roadmap => ViewLayout::Roadmap,
    }
}

fn sort(input: Vec<TaskSortDto>) -> DomainResult<ViewSort> {
    let levels = input
        .into_iter()
        .map(|level| TaskSort {
            field: match level.field {
                TaskSortFieldDto::Title => TaskSortField::Title,
                TaskSortFieldDto::Status => TaskSortField::Status,
                TaskSortFieldDto::Priority => TaskSortField::Priority,
                TaskSortFieldDto::Start => TaskSortField::Start,
                TaskSortFieldDto::Due => TaskSortField::Due,
            },
            direction: match level.direction {
                SortDirectionDto::Asc => SortDirection::Asc,
                SortDirectionDto::Desc => SortDirection::Desc,
            },
        })
        .collect();
    ViewSort::new(levels)
}

fn sort_dto(level: &TaskSort) -> TaskSortDto {
    TaskSortDto {
        field: match level.field {
            TaskSortField::Title => TaskSortFieldDto::Title,
            TaskSortField::Status => TaskSortFieldDto::Status,
            TaskSortField::Priority => TaskSortFieldDto::Priority,
            TaskSortField::Start => TaskSortFieldDto::Start,
            TaskSortField::Due => TaskSortFieldDto::Due,
        },
        direction: match level.direction {
            SortDirection::Asc => SortDirectionDto::Asc,
            SortDirection::Desc => SortDirectionDto::Desc,
        },
    }
}

fn source_id(field: &str, input: Option<Option<String>>) -> DomainResult<Option<Option<Uuid>>> {
    input
        .map(|value| value.as_deref().map(|id| record_id(field, id)).transpose())
        .transpose()
}

fn layout_dto(value: ViewLayout) -> ViewLayoutDto {
    match value {
        ViewLayout::Table => ViewLayoutDto::Table,
        ViewLayout::Board => ViewLayoutDto::Board,
        ViewLayout::Roadmap => ViewLayoutDto::Roadmap,
    }
}

fn dto(view: &ProjectView) -> ViewDto {
    let record = view.record();
    ViewDto {
        id: view.id().to_string(),
        project_id: view.project_id().to_string(),
        title: view.title().to_owned(),
        layout: layout_dto(view.layout()),
        visible_field_ids: view
            .visible_field_ids()
            .iter()
            .map(ToString::to_string)
            .collect(),
        board_column_field_id: view.board_column_field_id().map(|id| id.to_string()),
        table_column_widths: view.table_column_widths().clone(),
        table_columns: view.table_columns().to_vec(),
        table_grouping: match view.table_grouping() {
            TableGrouping::None => TableGroupingDto::None,
            TableGrouping::Status => TableGroupingDto::Status,
            TableGrouping::Priority => TableGroupingDto::Priority,
            TableGrouping::Assignee => TableGroupingDto::Assignee,
        },
        board_swimlane: match view.board_swimlane() {
            BoardSwimlane::None => BoardSwimlaneDto::None,
            BoardSwimlane::Priority => BoardSwimlaneDto::Priority,
            BoardSwimlane::Assignee => BoardSwimlaneDto::Assignee,
        },
        roadmap_start_field_id: view.roadmap_start_field_id().map(|id| id.to_string()),
        roadmap_end_field_id: view.roadmap_end_field_id().map(|id| id.to_string()),
        filter: view.filter().to_owned(),
        sort: view.sort().levels().iter().map(sort_dto).collect(),
        order: view.order(),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

pub(crate) fn details(view: &ProjectView) -> impl IntoResponse + use<> {
    let data = dto(view);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views", tag = "views",
    operation_id = "listViews",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Live views ordered by order and ID", body = ListResponse<ViewDto>),
        (status = 400, description = "Invalid project ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    ResourceId(project_id): ResourceId,
    CanView(access): CanView,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<ViewDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .views
        .list(access.owner, project_id, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    }))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/views", tag = "views",
    operation_id = "createView",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current project ETag")
    ),
    request_body = CreateViewRequest,
    responses(
        (status = 201, description = "View created", body = DetailsResponse<ViewDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid project ID, view or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 412, description = "Stale project revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(project_id): ResourceId,
    condition: IfMatch,
    JsonBody(input): JsonBody<CreateViewRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, project_id);
    let view = state
        .views
        .create(
            edit,
            None,
            NewView {
                title: input.title,
                layout: layout(input.layout),
                filter: input.filter.unwrap_or_default(),
                sort: sort(input.sort.unwrap_or_default())?,
                order: input.order,
            },
        )
        .await?;
    let location = format!("/api/v1/projects/{project_id}/views/{}", view.id());
    Ok((StatusCode::CREATED, [(LOCATION, location)], details(&view)))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/views/{viewId}/duplicate", tag = "views",
    operation_id = "duplicateView",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current source view ETag")
    ),
    responses(
        (status = 201, description = "View duplicated", body = DetailsResponse<ViewDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or view not found", body = ErrorResponse),
        (status = 412, description = "Stale source view revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn duplicate(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    condition: IfMatch,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.view_id);
    let view = state.views.duplicate(ids.project_id, edit).await?;
    let location = format!("/api/v1/projects/{}/views/{}", ids.project_id, view.id());
    Ok((StatusCode::CREATED, [(LOCATION, location)], details(&view)))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/views/{viewId}/move/{direction}", tag = "views",
    operation_id = "moveViewTab",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("direction" = String, Path, description = "earlier or later"),
        ("If-Match" = String, Header, description = "Current project ETag")
    ),
    responses(
        (status = 204, description = "Tab moved, or already at the requested edge"),
        (status = 400, description = "Invalid ID, direction or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or view not found", body = ErrorResponse),
        (status = 412, description = "Stale project revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn move_tab(
    State(state): State<AppState>,
    caller: Caller,
    ViewMovePath { ids, earlier }: ViewMovePath,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit(caller.user_id, ids.project_id);
    state.views.move_view(edit, ids.view_id, earlier).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}", tag = "views",
    operation_id = "getView",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current view", body = DetailsResponse<ViewDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    ids: ViewIds,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let view = state
        .views
        .get(access.owner, ids.project_id, ids.view_id)
        .await?;
    Ok(details(&view))
}

#[utoipa::path(
    patch, path = "/api/v1/projects/{projectId}/views/{viewId}", tag = "views",
    operation_id = "patchView",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag")
    ),
    request_body = PatchViewRequest,
    responses(
        (status = 200, description = "Updated view", body = DetailsResponse<ViewDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchViewRequest>,
) -> Result<impl IntoResponse, HttpError> {
    if input == PatchViewRequest::default() {
        return Err(DomainError::validation("Provide at least one field to update.").into());
    }
    let edit = condition.edit(caller.user_id, ids.view_id);
    let patch = ViewPatch {
        title: input.title,
        layout: input.layout.map(layout),
        visible_field_ids: input
            .visible_field_ids
            .map(|ids| {
                ids.iter()
                    .map(|id| record_id("visibleFieldIds", id))
                    .collect::<DomainResult<Vec<_>>>()
            })
            .transpose()?,
        board_column_field_id: source_id("boardColumnFieldId", input.board_column_field_id)?,
        table_column_widths: input.table_column_widths,
        table_columns: input.table_columns,
        table_grouping: input.table_grouping.map(|value| match value {
            TableGroupingDto::None => TableGrouping::None,
            TableGroupingDto::Status => TableGrouping::Status,
            TableGroupingDto::Priority => TableGrouping::Priority,
            TableGroupingDto::Assignee => TableGrouping::Assignee,
        }),
        board_swimlane: input.board_swimlane.map(|value| match value {
            BoardSwimlaneDto::None => BoardSwimlane::None,
            BoardSwimlaneDto::Priority => BoardSwimlane::Priority,
            BoardSwimlaneDto::Assignee => BoardSwimlane::Assignee,
        }),
        roadmap_start_field_id: source_id("roadmapStartFieldId", input.roadmap_start_field_id)?,
        roadmap_end_field_id: source_id("roadmapEndFieldId", input.roadmap_end_field_id)?,
        filter: input.filter,
        sort: input.sort.map(sort).transpose()?,
        order: input.order,
    };
    let view = state
        .views
        .change(ids.project_id, edit, ViewChange::update(patch))
        .await?;
    Ok(details(&view))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/views/{viewId}", tag = "views",
    operation_id = "deleteView",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag")
    ),
    responses(
        (status = 204, description = "View deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit(caller.user_id, ids.view_id);
    state
        .views
        .change(ids.project_id, edit, ViewChange::Delete)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
