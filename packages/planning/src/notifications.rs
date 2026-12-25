//! What the caller is told about shared work, and what they turned off.

use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::{Extension, Json};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, MarkNotificationRequest, NotificationDto,
    NotificationKindDto, NotificationSettingsDto,
};
use milestones_core::{DomainError, DomainResult, NotificationKind, NotificationSettings, Shared};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::Planning;
use crate::check_expected_owner;
use crate::input::{Page, ResourceId, record_id};
use crate::sharing::SavedNames;

const MAX_MUTED: usize = 1000;

pub fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(mark))
        .routes(routes!(read_all))
        .routes(routes!(settings, save_settings))
        .route_layer(from_fn(check_expected_owner))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    #[serde(default)]
    unread: bool,
    limit: Option<u32>,
    offset: Option<u32>,
}

/// Assignments, mentions and comments, without tasks the caller can no longer open.
#[utoipa::path(
    get, path = "/api/v1/notifications", tag = "notifications",
    operation_id = "listNotifications",
    security(("bearerAuth" = [])),
    params(("unread" = Option<bool>, Query, description = "Only unread ones."), Page),
    responses(
        (status = 200, description = "Newest first", body = ListResponse<NotificationDto>),
        (status = 400, description = "Invalid query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    caller: Caller,
    saved: Option<Extension<SavedNames>>,
    query: Result<Query<Filter>, QueryRejection>,
) -> Result<Json<ListResponse<NotificationDto>>, HttpError> {
    let Query(query) = query.map_err(|_| {
        DomainError::validation("Use unread with true or false, and unsigned limit and offset.")
    })?;
    let page = Page {
        limit: query.limit,
        offset: query.offset,
    }
    .options()?;
    let found = state
        .notifications
        .list(caller.user_id, query.unread, page)
        .await?;
    let names = state
        .people
        .known(found.items.iter().map(|item| item.actor))
        .await?;
    let items = found
        .items
        .into_iter()
        .map(|item| NotificationDto {
            id: item.id.to_string(),
            kind: match item.kind {
                NotificationKind::Assigned => NotificationKindDto::Assigned,
                NotificationKind::Mentioned => NotificationKindDto::Mentioned,
                NotificationKind::Commented => NotificationKindDto::Commented,
            },
            actor: names.get(&item.actor).map(|person| person.name.clone()),
            actor_username: names.get(&item.actor).map(|person| person.username.clone()),
            saved_name: saved
                .as_ref()
                .and_then(|names| names.get(&(Shared::Project(item.project), item.actor)))
                .cloned(),
            project_id: item.project.to_string(),
            project_title: item.project_title,
            task_id: item.work.to_string(),
            task_title: item.work_title,
            read: item.read,
            created_at: item.created_at.to_string(),
        })
        .collect();
    Ok(Json(ListResponse {
        items,
        total: found.total,
    }))
}

/// Marks one as read or unread.
#[utoipa::path(
    patch, path = "/api/v1/notifications/{notificationId}", tag = "notifications",
    operation_id = "markNotification",
    security(("bearerAuth" = [])),
    params(("notificationId" = String, Path, format = "uuid")),
    request_body = MarkNotificationRequest,
    responses(
        (status = 204, description = "Marked"),
        (status = 400, description = "Invalid ID or request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "Notification not found", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse)
    )
)]
async fn mark(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
    JsonBody(input): JsonBody<MarkNotificationRequest>,
) -> Result<StatusCode, HttpError> {
    if !state
        .notifications
        .set_read(caller.user_id, id, input.read)
        .await?
    {
        return Err(DomainError::not_found("Notification", id.to_string()).into());
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Marks everything as read.
#[utoipa::path(
    post, path = "/api/v1/notifications/read", tag = "notifications",
    operation_id = "readNotifications",
    security(("bearerAuth" = [])),
    responses(
        (status = 204, description = "Marked"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn read_all(State(state): State<Planning>, caller: Caller) -> Result<StatusCode, HttpError> {
    state.notifications.read_all(caller.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What the caller is told about.
#[utoipa::path(
    get, path = "/api/v1/notification-settings", tag = "notifications",
    operation_id = "getNotificationSettings",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "The settings", body = DetailsResponse<NotificationSettingsDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn settings(
    State(state): State<Planning>,
    caller: Caller,
) -> Result<Json<DetailsResponse<NotificationSettingsDto>>, HttpError> {
    let settings = state.notifications.settings(caller.user_id).await?;
    Ok(Json(DetailsResponse {
        data: NotificationSettingsDto {
            assigned: settings.assigned,
            mentioned: settings.mentioned,
            commented: settings.commented,
            muted_projects: settings.muted.iter().map(ToString::to_string).collect(),
        },
    }))
}

/// Replaces what the caller is told about from now on.
#[utoipa::path(
    put, path = "/api/v1/notification-settings", tag = "notifications",
    operation_id = "saveNotificationSettings",
    security(("bearerAuth" = [])),
    request_body = NotificationSettingsDto,
    responses(
        (status = 204, description = "Saved. Projects the caller cannot open are ignored"),
        (status = 400, description = "Invalid settings", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse)
    )
)]
async fn save_settings(
    State(state): State<Planning>,
    caller: Caller,
    JsonBody(input): JsonBody<NotificationSettingsDto>,
) -> Result<StatusCode, HttpError> {
    if input.muted_projects.len() > MAX_MUTED {
        return Err(DomainError::validation("Mute at most 1,000 projects.")
            .with_field("mutedProjects")
            .into());
    }
    let muted = input
        .muted_projects
        .iter()
        .map(|id| record_id("mutedProjects", id))
        .collect::<DomainResult<_>>()?;
    let settings = NotificationSettings {
        assigned: input.assigned,
        mentioned: input.mentioned,
        commented: input.commented,
        muted,
    };
    state
        .notifications
        .save_settings(caller.user_id, &settings)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
