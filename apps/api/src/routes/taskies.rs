//! Read-only projection of the owner's planning data in the Taskies sync format.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::{Extension, Json};
use milestones_contracts::ErrorResponse;
use milestones_core::Priority;
use milestones_core::domains::taskies::{Fields, Kind, PullPage, PullRecord, cursor};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{AppState, BrowserRequest};

const LINK_HEADER: HeaderName = HeaderName::from_static("x-taskies-link");

#[derive(Serialize, ToSchema)]
struct Capability {
    app: &'static str,
    enabled: bool,
    mode: &'static str,
}

pub fn capability_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(capability))
}

#[utoipa::path(
    get, path = "/api/v1/links/taskies", tag = "integrations",
    operation_id = "getTaskiesLinkCapability",
    responses(
        (status = 200, description = "Milestones supports Taskies pull previews", body = Capability),
        (status = 403, description = "Taskies links are disabled on this route", body = ErrorResponse)
    )
)]
async fn capability(
    State(state): State<AppState>,
    browser: Option<Extension<BrowserRequest>>,
) -> Result<Json<Capability>, HttpError> {
    if !state.config.taskies_links_enabled || browser.is_some() {
        return Err(disabled());
    }
    Ok(Json(Capability {
        app: "milestones",
        enabled: true,
        mode: "pull",
    }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct PullRequest {
    #[serde(default)]
    cursor: i64,
    #[serde(default)]
    push: Vec<Value>,
}

#[derive(Serialize, ToSchema)]
struct PullResponse {
    cursor: i64,
    accepted: Vec<Value>,
    rejected: Vec<Value>,
    pull: Vec<WireRecord>,
    more: bool,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct WireRecord {
    kind: &'static str,
    id: Uuid,
    data: Option<Value>,
    seq: i64,
    updated_at: i64,
}

impl From<PullPage> for PullResponse {
    fn from(page: PullPage) -> Self {
        Self {
            cursor: page.cursor,
            accepted: Vec::new(),
            rejected: Vec::new(),
            pull: page.records.into_iter().map(WireRecord::from).collect(),
            more: page.more,
        }
    }
}

impl From<PullRecord> for WireRecord {
    fn from(record: PullRecord) -> Self {
        let kind = match record.kind {
            Kind::Project => "projects",
            Kind::Task => "tasks",
            Kind::Label => "labels",
        };
        let data = record
            .fields
            .map(|fields| record_data(&record.id, record.created_at, record.updated_at, fields));
        Self {
            kind,
            id: record.id,
            data,
            seq: record.sequence,
            updated_at: record.updated_at,
        }
    }
}

fn record_data(id: &Uuid, created_at: i64, updated_at: i64, fields: Fields) -> Value {
    match fields {
        Fields::Project { title } => json!({
            "id": id, "name": title, "parentId": null, "color": "", "inbox": false,
            "order": 0, "createdAt": created_at, "updatedAt": updated_at
        }),
        Fields::Label { name } => json!({
            "id": id, "name": name, "color": "", "order": 0,
            "createdAt": created_at, "updatedAt": updated_at
        }),
        Fields::Task {
            project,
            parent,
            title,
            notes,
            start,
            due,
            priority,
            completed_at,
            order,
            labels,
            links,
        } => {
            let priority = match priority {
                Priority::Urgent => 1,
                Priority::High => 2,
                Priority::Medium => 3,
                Priority::Low => 4,
            };
            let links: Vec<_> = links
                .as_slice()
                .iter()
                .map(|link| {
                    json!({
                        "app": link.app().as_str(), "server": link.server(), "id": link.id()
                    })
                })
                .collect();
            json!({
                "id": id, "projectId": project, "parentId": parent, "sectionId": null,
                "title": title, "notes": notes, "start": day(start), "due": day(due),
                "priority": priority, "completedAt": completed_at, "order": order, "labels": labels,
                "createdAt": created_at, "updatedAt": updated_at, "links": links
            })
        }
    }
}

fn day(date: Option<String>) -> Option<Value> {
    date.map(|date| json!({ "date": date, "time": null }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(pull))
}

#[utoipa::path(
    post, path = "/api/v1/sync", tag = "integrations",
    operation_id = "pullTaskiesPlanning",
    security(("bearerAuth" = [])),
    params(("X-Taskies-Link" = String, Header, description = "Set to 1 on every peer request")),
    request_body = PullRequest,
    responses(
        (status = 200, description = "Taskies-format owner-scoped planning records", body = PullResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Taskies links are disabled or the marker is missing", body = ErrorResponse),
        (status = 422, description = "This projection is read-only", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn pull(
    State(state): State<AppState>,
    caller: Caller,
    browser: Option<Extension<BrowserRequest>>,
    headers: HeaderMap,
    JsonBody(request): JsonBody<PullRequest>,
) -> Result<Json<PullResponse>, HttpError> {
    gate(
        state.config.taskies_links_enabled,
        browser.is_some(),
        &headers,
    )?;
    let after = request.after()?;
    let page = state.taskies.pull(caller.user_id, after).await?;
    Ok(Json(page.into()))
}

fn gate(enabled: bool, browser: bool, headers: &HeaderMap) -> Result<(), HttpError> {
    if !enabled || browser || !headers.get_all(&LINK_HEADER).iter().eq(["1"]) {
        return Err(disabled());
    }
    Ok(())
}

fn disabled() -> HttpError {
    HttpError::Status {
        status: StatusCode::FORBIDDEN,
        message: "Taskies links require server opt-in and the native API.",
        code: "TASKIES_LINK_DISABLED",
    }
}

impl PullRequest {
    fn after(self) -> Result<i64, HttpError> {
        if !self.push.is_empty() {
            return Err(HttpError::Status {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                message: "This server currently supports pulling Milestones records only.",
                code: "TASKIES_LINK_READ_ONLY",
            });
        }
        Ok(cursor(self.cursor)?)
    }
}

#[cfg(test)]
mod tests;
