use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::response::IntoResponse;
use jiff::{Timestamp, civil::Date, tz::Offset};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, MoveTaskRequest, TaskDto, ViewDto,
};
use milestones_core::{DomainError, DomainResult, TaskFilter, TaskMove, WorkParent};
use milestones_middleware::{Caller, HttpError, JsonBody, VIEW_REVISION_HEADER};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::{Uuid, Variant, Version, fmt::Hyphenated};

use crate::config::AppState;
use crate::routes::input::{IfMatch, Page, TaskId, ViewIds};
use crate::routes::{tasks, views};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(move_task))
}

fn anchor(field: &str, value: Option<String>) -> DomainResult<Option<Uuid>> {
    value
        .map(|value| {
            value
                .parse::<Hyphenated>()
                .ok()
                .map(Hyphenated::into_uuid)
                .filter(|id| {
                    id.get_variant() == Variant::RFC4122
                        && id.get_version() == Some(Version::SortRand)
                })
                .ok_or_else(|| DomainError::validation("Enter a UUIDv7 task ID.").with_field(field))
        })
        .transpose()
}

fn movement(task_id: Uuid, input: MoveTaskRequest) -> DomainResult<TaskMove> {
    let task_revision = input
        .task_revision
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == input.task_revision)
        .ok_or_else(|| {
            DomainError::validation("Enter a positive task revision.").with_field("taskRevision")
        })?;
    Ok(TaskMove {
        task_id,
        task_revision,
        previous_id: anchor("previousId", input.previous_id)?,
        next_id: anchor("nextId", input.next_id)?,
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
    /// Built-in task filters. Use spaces for AND, commas for OR within a field,
    /// and a leading minus for NOT. Relative dates use the UTC calendar day.
    #[param(
        max_length = 2048,
        example = "is:open priority:high,urgent -due:<@today"
    )]
    filter: Option<String>,
}

fn parse_filter(query: Option<&str>, today: Date) -> DomainResult<TaskFilter> {
    TaskFilter::parse(query.unwrap_or_default(), today).map_err(|error| {
        DomainError::validation(error.message)
            .with_field("filter")
            .with_context("start", error.start)
            .with_context("end", error.end)
    })
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/tasks", tag = "views",
    operation_id = "listViewTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Live top-level tasks in view order. The order field retains the project fallback.", body = ListResponse<TaskDto>,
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
    let page = Page {
        limit: filters.limit,
        offset: filters.offset,
    }
    .options()?;
    let today = Offset::UTC.to_datetime(Timestamp::now()).date();
    let filter = parse_filter(filters.filter.as_deref(), today)?;
    let (revision, page) = state
        .views
        .tasks(caller.user_id, ids.project_id, ids.view_id, &filter, page)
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
        (status = 422, description = "Business rule violation", body = ErrorResponse),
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

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::civil::date;

    #[test]
    fn relative_filters_share_the_supplied_calendar_day() -> DomainResult<()> {
        let today = date(2028, 2, 29);
        assert_eq!(
            parse_filter(Some("start:>=@today-1d due:<@today+1d"), today)?,
            parse_filter(Some("start:>=2028-02-28 due:<2028-03-01"), today)?
        );
        assert_eq!(parse_filter(None, today)?, TaskFilter::default());
        Ok(())
    }
}
