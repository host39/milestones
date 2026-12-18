mod aggregates;
mod wip;

use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::response::IntoResponse;
use jiff::{Timestamp, tz::Offset};
use milestones_contracts::{
    BoardColumnValueDto, BoardSourceDto, BoardTaskDto, BoardTasksDto, DetailsResponse,
    ErrorResponse, ListResponse, MoveBoardTaskRequest, MoveTaskRequest, RoadmapDatesDto,
    RoadmapTaskDto, TaskDto, TaskValuesDto, ViewDto, ViewValuesDto,
};
use milestones_core::{
    BoardSource, ColumnLane, ColumnValue, DomainError, DomainResult, PaginationOptions,
    RoadmapEdit, TaskMove, ViewFilter, WorkParent,
};
use milestones_middleware::{Caller, HttpError, JsonBody, VIEW_REVISION_HEADER};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::input::{
    IfMatch, Page, TaskId, ViewIds, calendar_date, record_id, selectors, task_revision,
};
use crate::routes::{OWNER_HEADER, field_options, fields, tasks, views};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(field_values))
        .routes(routes!(list_board_tasks))
        .routes(routes!(list_roadmap_tasks))
        .routes(routes!(move_task))
        .routes(routes!(move_column))
        .routes(routes!(set_dates))
        .merge(wip::router())
        .merge(aggregates::router())
}

fn movement(task_id: Uuid, input: MoveTaskRequest) -> DomainResult<TaskMove> {
    let task_revision = task_revision("taskRevision", &input.task_revision)?;
    Ok(TaskMove {
        task_id,
        task_revision,
        previous_id: input
            .previous_id
            .as_deref()
            .map(|id| record_id("previousId", id))
            .transpose()?,
        next_id: input
            .next_id
            .as_deref()
            .map(|id| record_id("nextId", id))
            .transpose()?,
        status: input.status.map(tasks::status),
    })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct Filters {
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
    /// Omit to use the saved filter or send an empty value to show all tasks.
    /// Use spaces for AND, commas for OR within a field,
    /// and a leading minus for NOT. Relative dates use the UTC calendar day.
    /// Iteration predicates match any live iteration field assigned to the task.
    /// Use iteration:@current for a cycle containing today (both dates inclusive),
    /// iteration:@next for the first future cycle, or iteration:@previous for the latest ended cycle.
    /// During a break there is no current cycle.
    /// Estimate points use estimate:>3 or estimate:0. Use has:estimate or no:estimate
    /// to distinguish assigned points (including zero) from an unset estimate.
    /// Number fields use number.<field-uuid>:>=3, with =, <, <=, > or >=.
    /// The field must be a live Number field in this project. An unset value only matches a negated clause.
    /// Date fields use date.<field-uuid>:<=@today+7d with the same comparisons as start and due.
    /// Use has:date.<field-uuid> and no:date.<field-uuid> to test whether a Date field is set.
    /// Label names and project goal titles match exactly, including case.
    /// Quote spaces and commas. Use has:label, no:label, has:goal or no:goal for presence.
    #[param(
        max_length = 2048,
        example = "is:open number.018d0000-0000-7000-8000-000000000001:>=3"
    )]
    filter: Option<String>,
}

impl Filters {
    fn resolve(self) -> DomainResult<(ViewFilter, PaginationOptions)> {
        let page = Page {
            limit: self.limit,
            offset: self.offset,
        }
        .options()?;
        let today = Offset::UTC.to_datetime(Timestamp::now()).date();
        Ok((ViewFilter::parse(self.filter.as_deref(), today)?, page))
    }
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/tasks", tag = "views",
    operation_id = "listViewTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Live top-level tasks in saved sort order. Missing dates sort last. Ties use manual view rank, project order and task ID. The order field retains the project fallback.", body = ListResponse<TaskDto>,
            headers(("X-View-Revision" = String, description = "Decimal saved-view revision read with this page"))),
        (status = 400, description = "Invalid ID, pagination or filter. Filter errors include zero-based character offsets start and end (exclusive) in details.", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(filters) =
        query.map_err(|_| DomainError::validation("Enter valid task filters and pagination."))?;
    let (filter, page) = filters.resolve()?;
    let (revision, page) = state
        .views
        .tasks(caller.user_id, ids.project_id, ids.view_id, filter, page)
        .await?;
    let parent = WorkParent::Project(ids.project_id);
    Ok((
        [(VIEW_REVISION_HEADER, revision.to_string())],
        Json(ListResponse {
            items: page
                .items
                .iter()
                .map(|task| tasks::dto(parent, task))
                .collect(),
            total: page.total,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ValueSelection {
    task_ids: String,
    filter: Option<String>,
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/field-values", tag = "views",
    operation_id = "listViewFieldValues",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("taskIds" = String, Query, description = "1 to 50 distinct comma-separated UUIDv7 IDs. Task count times visible field count must be at most 400."),
        ("filter" = Option<String>, Query, description = "Omit for the saved filter or send an empty value for all tasks.")),
    responses(
        (status = 200, description = "Display values for the requested live top-level tasks within the effective Table or Board filter. Inaccessible and nonmatching IDs are omitted.", body = DetailsResponse<ViewValuesDto>,
            headers(("X-View-Revision" = String), ("X-Milestones-Owner" = String))),
        (status = 400, description = "Invalid IDs, filter or batch size", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 422, description = "Table or Board with visible fields required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn field_values(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    query: Result<Query<ValueSelection>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(input) =
        query.map_err(|_| DomainError::validation("Enter task IDs and an optional filter."))?;
    let tasks = selectors("taskIds", Some(&input.task_ids))?;
    let today = Offset::UTC.to_datetime(Timestamp::now()).date();
    let filter = ViewFilter::parse(input.filter.as_deref(), today)?;
    let (revision, values) = state
        .views
        .field_values(caller.user_id, ids.project_id, ids.view_id, filter, &tasks)
        .await?;
    let data = ViewValuesDto {
        board_field_revision: values.board_field_revision.map(|value| value.to_string()),
        fields: values.fields.iter().map(fields::dto).collect(),
        items: values
            .items
            .into_iter()
            .map(|item| TaskValuesDto {
                task_id: item.task_id.to_string(),
                task_revision: item.task_revision.to_string(),
                values: item.values,
            })
            .collect(),
    };
    Ok((
        [
            (VIEW_REVISION_HEADER, revision.to_string()),
            (OWNER_HEADER, caller.user_id.to_string()),
        ],
        Json(DetailsResponse { data }),
    ))
}

/// Read a page of Board tasks and the selected custom column source.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/board-tasks", tag = "views",
    operation_id = "listBoardTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Custom column source and live top-level tasks in saved sort order", body = DetailsResponse<BoardTasksDto>,
            headers(("X-View-Revision" = String, description = "Decimal saved-view revision read with this page"))),
        (status = 400, description = "Invalid ID, pagination or filter", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project, view or column field not found", body = ErrorResponse),
        (status = 422, description = "Custom Board required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_board_tasks(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(filters) =
        query.map_err(|_| DomainError::validation("Enter valid task filters and pagination."))?;
    let (filter, page) = filters.resolve()?;
    let (revision, board) = state
        .views
        .board_tasks(caller.user_id, ids.project_id, ids.view_id, filter, page)
        .await?;
    let parent = WorkParent::Project(ids.project_id);
    Ok((
        [(VIEW_REVISION_HEADER, revision.to_string())],
        Json(DetailsResponse {
            data: BoardTasksDto {
                field_id: board.field_id.to_string(),
                field_revision: board.field_revision.to_string(),
                source: match board.source {
                    BoardSource::SingleSelect(options) => BoardSourceDto::SingleSelect {
                        options: options.into_iter().map(field_options::dto).collect(),
                    },
                    BoardSource::Iteration => BoardSourceDto::Iteration,
                },
                items: board
                    .page
                    .items
                    .into_iter()
                    .map(|item| BoardTaskDto {
                        task: tasks::dto(parent, &item.task),
                        column_id: item.column_id.map(|id| id.to_string()),
                    })
                    .collect(),
                total: board.page.total,
            },
        }),
    ))
}

/// Read the effective start and end from the Roadmap's saved sources.
/// An unset custom date is null. The embedded task retains its built-in dates.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/roadmap-tasks", tag = "views",
    operation_id = "listRoadmapTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Live top-level tasks in saved sort order with effective dates", body = ListResponse<RoadmapTaskDto>,
            headers(("X-View-Revision" = String, description = "Decimal saved-view revision read with this page"))),
        (status = 400, description = "Invalid ID, pagination or filter", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 422, description = "Roadmap layout required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_roadmap_tasks(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(filters) =
        query.map_err(|_| DomainError::validation("Enter valid task filters and pagination."))?;
    let (filter, page) = filters.resolve()?;
    let (revision, page) = state
        .views
        .roadmap_tasks(caller.user_id, ids.project_id, ids.view_id, filter, page)
        .await?;
    let parent = WorkParent::Project(ids.project_id);
    Ok((
        [(VIEW_REVISION_HEADER, revision.to_string())],
        Json(ListResponse {
            items: page
                .items
                .into_iter()
                .map(|row| RoadmapTaskDto {
                    task: tasks::dto(parent, &row.task),
                    start: row.start.map(|day| day.to_string()),
                    end: row.end.map(|day| day.to_string()),
                })
                .collect(),
            total: page.total,
        }),
    ))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/views/{viewId}/tasks/{taskId}/move", tag = "views",
    operation_id = "moveViewTask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag")
    ),
    request_body = MoveTaskRequest,
    responses(
        (status = 200, description = "View after moving the task", body = DetailsResponse<ViewDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid destination, ID, revision or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View or task not found", body = ErrorResponse),
        (status = 412, description = "Stale view, task or destination neighbors", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Sorted views require manual order before moves. Other layout or project restrictions may apply.", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn move_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    TaskId(task_id): TaskId,
    condition: IfMatch,
    JsonBody(input): JsonBody<MoveTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.view_id);
    let view = state
        .views
        .move_task(ids.project_id, edit, movement(task_id, input)?)
        .await?;
    Ok(views::details(&view))
}

/// Move within or between columns of the Board's selected custom field.
#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/views/{viewId}/tasks/{taskId}/move-column", tag = "views",
    operation_id = "moveViewTaskColumn",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag")
    ),
    request_body = MoveBoardTaskRequest,
    responses(
        (status = 200, description = "View after the atomic column and order change", body = DetailsResponse<ViewDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid destination, value type, ID, revision or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View, task or destination value not found", body = ErrorResponse),
        (status = 412, description = "Stale view, selected field, task or destination neighbors", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "The view or project does not allow moves", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn move_column(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    TaskId(task_id): TaskId,
    condition: IfMatch,
    JsonBody(input): JsonBody<MoveBoardTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.view_id);
    let lane = ColumnLane {
        field_id: record_id("fieldId", &input.field_id)?,
        field_revision: task_revision("fieldRevision", &input.field_revision)?,
        value: input
            .value
            .map(|value| match value {
                BoardColumnValueDto::SingleSelect { value } => {
                    record_id("value", &value).map(ColumnValue::Option)
                }
                BoardColumnValueDto::Iteration { value } => {
                    record_id("value", &value).map(ColumnValue::Iteration)
                }
            })
            .transpose()?,
    };
    let movement = movement(
        task_id,
        MoveTaskRequest {
            task_revision: input.task_revision,
            previous_id: input.previous_id,
            next_id: input.next_id,
            status: None,
        },
    )?;
    let view = state
        .views
        .move_column(ids.project_id, edit, movement, lane)
        .await?;
    Ok(views::details(&view))
}

/// Set both dates from the Roadmap’s current sources in one task revision.
#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/views/{viewId}/tasks/{taskId}/dates", tag = "views",
    operation_id = "setRoadmapTaskDates",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag")
    ),
    request_body = RoadmapDatesDto,
    responses(
        (status = 200, description = "Effective dates and resulting task revision", body = DetailsResponse<RoadmapDatesDto>, headers(("X-View-Revision" = String))),
        (status = 400, description = "Invalid date range, ID, revision or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View, task or source field not found", body = ErrorResponse),
        (status = 412, description = "Stale view or task", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "The view or project does not allow Roadmap edits", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn set_dates(
    State(state): State<AppState>,
    caller: Caller,
    ids: ViewIds,
    TaskId(task_id): TaskId,
    condition: IfMatch,
    JsonBody(mut input): JsonBody<RoadmapDatesDto>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.view_id);
    let dates = RoadmapEdit {
        task_id,
        task_revision: task_revision("taskRevision", &input.task_revision)?,
        start: input
            .start
            .as_deref()
            .map(|value| calendar_date("start", value))
            .transpose()?,
        end: input
            .end
            .as_deref()
            .map(|value| calendar_date("end", value))
            .transpose()?,
    };
    input.task_revision = state
        .views
        .set_dates(ids.project_id, edit, dates)
        .await?
        .to_string();
    Ok((
        [(VIEW_REVISION_HEADER, edit.expected_revision.to_string())],
        Json(DetailsResponse { data: input }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::civil::date;

    #[test]
    fn relative_filters_share_the_supplied_calendar_day() -> DomainResult<()> {
        let today = date(2028, 2, 29);
        assert_eq!(
            ViewFilter::parse(Some("start:>=@today-1d due:<@today+1d"), today)?,
            ViewFilter::parse(Some("start:>=2028-02-28 due:<2028-03-01"), today)?
        );
        assert_eq!(ViewFilter::parse(None, today)?, ViewFilter::Saved(today));
        Ok(())
    }
}
