//! Owner-scoped planning projection and optional reciprocal reference writes.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::{Extension, Json};
use milestones_contracts::ErrorResponse;
use milestones_core::domains::taskies::{
    Accepted, Kind, MAX_SEQUENCE, PairedTaskCreate, PlanningField, PullPage, PullRecord,
    ReferencePush, Rejected, SyncPage, cursor,
};
use milestones_core::{AppLink, DomainError, LinkApp};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::{Builder, Uuid, Variant, Version};

use crate::{AppState, BrowserRequest};

const LINK_HEADER: HeaderName = HeaderName::from_static("x-taskies-link");

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Capability {
    app: &'static str,
    enabled: bool,
    mode: &'static str,
    reference_writes: bool,
    completion_writes: bool,
    leaf_completion_writes: bool,
    recurrence_writes: bool,
    title_writes: bool,
    notes_writes: bool,
    paired_task_creates: bool,
    planning_writes: bool,
    deletion_writes: bool,
    project_previews: bool,
    time_writes: bool,
    label_links: bool,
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
        project_previews: true,
        time_writes: state.config.taskies_reference_writes_enabled,
        label_links: state.config.taskies_reference_writes_enabled,
        reference_writes: state.config.taskies_reference_writes_enabled,
        completion_writes: state.config.taskies_reference_writes_enabled,
        leaf_completion_writes: state.config.taskies_reference_writes_enabled,
        recurrence_writes: state.config.taskies_reference_writes_enabled,
        title_writes: state.config.taskies_reference_writes_enabled,
        notes_writes: state.config.taskies_reference_writes_enabled,
        planning_writes: state.config.taskies_reference_writes_enabled,
        deletion_writes: state.config.taskies_task_deletions_enabled
            && state.config.taskies_reference_writes_enabled,
        paired_task_creates: state.config.taskies_task_creates_enabled
            && state.config.taskies_reference_writes_enabled,
    }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SyncRequest {
    task_id: Option<Uuid>,
    project_id: Option<Uuid>,
    paired_create: Option<WireCreate>,
    paired_time: Option<WireTimeImport>,
    paired_label: Option<WireLabel>,
    labels_project_id: Option<Uuid>,
    paired_deletion_state: Option<DeletionTarget>,
    #[serde(default)]
    cursor: i64,
    #[serde(default)]
    push: Vec<WirePush>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WirePush {
    kind: String,
    id: String,
    base: Option<i64>,
    data: Value,
    updated_at: i64,
    completion_for: Option<ReferenceTarget>,
    title_for: Option<ReferenceTarget>,
    notes_for: Option<ReferenceTarget>,
    planning_for: Option<PlanningTarget>,
    deletion_for: Option<ReferenceTarget>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WireCreate {
    project_id: Uuid,
    title: String,
    taskies_server: String,
    taskies_owner: Uuid,
    taskies_id: String,
    created_at: i64,
}

impl WireCreate {
    fn bind(self, owner: Uuid) -> Result<PairedTaskCreate, DomainError> {
        if self.project_id.get_variant() != Variant::RFC4122
            || self.project_id.get_version() != Some(Version::SortRand)
            || self.taskies_owner.is_nil()
            || self.taskies_owner.get_variant() != Variant::RFC4122
            || !(0..253_402_300_800_000).contains(&self.created_at)
        {
            return Err(DomainError::validation(
                "Use a valid project and Taskies task identity.",
            ));
        }
        let reference = AppLink::new(LinkApp::Taskies, self.taskies_server, self.taskies_id)?;
        let identity = json!([
            owner,
            self.taskies_owner,
            reference.server(),
            "tasks",
            reference.id()
        ]);
        let hash = Sha256::digest(identity.to_string().as_bytes());
        // UUIDv7 reserves the first six bytes for Unix milliseconds. Bind the
        // remaining random bits to the exact source task and both accounts.
        let mut bytes = [0; 16];
        bytes[..6].copy_from_slice(&self.created_at.to_be_bytes()[2..]);
        bytes[6..].copy_from_slice(&hash[..10]);
        let id = Builder::from_bytes(bytes)
            .with_variant(Variant::RFC4122)
            .with_version(Version::SortRand)
            .into_uuid();
        Ok(PairedTaskCreate {
            id,
            project: self.project_id,
            title: self.title,
            reference,
        })
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WireLabel {
    label_id: Uuid,
    base: i64,
    task_id: Uuid,
    task_base: i64,
    taskies_server: String,
    taskies_task_id: String,
    taskies_label_id: String,
    linked: bool,
    assign_project_id: Option<Uuid>,
}

impl TryFrom<WireLabel> for milestones_core::domains::taskies::PairedLabel {
    type Error = DomainError;

    fn try_from(input: WireLabel) -> Result<Self, DomainError> {
        Ok(Self {
            label: input.label_id,
            base: input.base,
            task: input.task_id,
            task_base: input.task_base,
            task_reference: AppLink::new(
                LinkApp::Taskies,
                input.taskies_server.clone(),
                input.taskies_task_id,
            )?,
            label_reference: AppLink::new(
                LinkApp::Taskies,
                input.taskies_server,
                input.taskies_label_id,
            )?,
            linked: input.linked,
            assign_project: input.assign_project_id,
        })
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WireTimeImport {
    task_id: Uuid,
    base: i64,
    taskies_server: String,
    taskies_id: String,
    source_owner: Uuid,
    task_created_at: i64,
    generation: i64,
    entries: Vec<milestones_planning::links::TaskiesTimeEntry>,
}

impl TryFrom<WireTimeImport> for milestones_core::domains::taskies::TimeImport {
    type Error = DomainError;

    fn try_from(body: WireTimeImport) -> Result<Self, DomainError> {
        Ok(Self {
            task: body.task_id,
            base: body.base,
            reference: AppLink::new(LinkApp::Taskies, body.taskies_server, body.taskies_id)?,
            source_owner: body.source_owner,
            task_created_at: body.task_created_at,
            generation: body.generation,
            entries: body.entries.into_iter().map(Into::into).collect(),
        })
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct ReferenceTarget {
    server: String,
    id: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct PlanningTarget {
    server: String,
    id: String,
    field: PlanningFieldName,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum PlanningFieldName {
    Schedule,
    Priority,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DeletionTarget {
    task_id: Uuid,
    server: String,
    id: String,
}

impl TryFrom<WirePush> for ReferencePush {
    type Error = DomainError;

    fn try_from(push: WirePush) -> Result<Self, DomainError> {
        if (usize::from(push.completion_for.is_some())
            + usize::from(push.title_for.is_some())
            + usize::from(push.notes_for.is_some())
            + usize::from(push.planning_for.is_some())
            + usize::from(push.deletion_for.is_some()))
            > 1
            || push.id.is_empty()
            || push.id.len() > 200
            || push.kind.is_empty()
            || push.kind.len() > 40
            || !(-MAX_SEQUENCE..=MAX_SEQUENCE).contains(&push.updated_at)
            || push.base.is_some_and(|base| cursor(base).is_err())
        {
            return Err(DomainError::validation(
                "Use a valid sync change identity and revision.",
            ));
        }
        Ok(Self {
            kind: push.kind,
            id: push.id,
            base: push.base,
            data: push.data,
            completion_for: push
                .completion_for
                .map(|reference| AppLink::new(LinkApp::Taskies, reference.server, reference.id))
                .transpose()?,
            title_for: push
                .title_for
                .map(|reference| AppLink::new(LinkApp::Taskies, reference.server, reference.id))
                .transpose()?,
            notes_for: push
                .notes_for
                .map(|reference| AppLink::new(LinkApp::Taskies, reference.server, reference.id))
                .transpose()?,
            planning_for: push
                .planning_for
                .map(|target| {
                    let field = match target.field {
                        PlanningFieldName::Schedule => PlanningField::Schedule,
                        PlanningFieldName::Priority => PlanningField::Priority,
                    };
                    AppLink::new(LinkApp::Taskies, target.server, target.id)
                        .map(|reference| (reference, field))
                })
                .transpose()?,
            deletion_for: push
                .deletion_for
                .map(|target| AppLink::new(LinkApp::Taskies, target.server, target.id))
                .transpose()?,
        })
    }
}

#[derive(Serialize, ToSchema)]
struct SyncResponse {
    cursor: i64,
    accepted: Vec<WireAccepted>,
    rejected: Vec<WireRejected>,
    pull: Vec<WireRecord>,
    more: bool,
}

#[derive(Serialize, ToSchema)]
struct WireAccepted {
    kind: &'static str,
    id: Uuid,
    seq: i64,
}

impl From<Accepted> for WireAccepted {
    fn from(value: Accepted) -> Self {
        Self {
            kind: "tasks",
            id: value.id,
            seq: value.sequence,
        }
    }
}

#[derive(Serialize, ToSchema)]
struct WireRejected {
    kind: String,
    id: String,
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    current: Option<WireVersion>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct WireVersion {
    data: Option<Value>,
    seq: i64,
    updated_at: i64,
}

impl From<Rejected> for WireRejected {
    fn from(value: Rejected) -> Self {
        match value {
            Rejected::Invalid { kind, id } => Self {
                kind,
                id,
                reason: "invalid",
                current: None,
            },
            Rejected::Conflict(record) => Self {
                kind: "tasks".into(),
                id: record.id.to_string(),
                reason: "conflict",
                current: Some(WireVersion {
                    data: record.data(),
                    seq: record.sequence,
                    updated_at: record.updated_at,
                }),
            },
        }
    }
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

impl From<PullPage> for SyncResponse {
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

impl From<SyncPage> for SyncResponse {
    fn from(result: SyncPage) -> Self {
        Self {
            accepted: result
                .accepted
                .into_iter()
                .map(WireAccepted::from)
                .collect(),
            rejected: result
                .rejected
                .into_iter()
                .map(WireRejected::from)
                .collect(),
            ..result.page.into()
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
        let data = record.data();
        Self {
            kind,
            id: record.id,
            data,
            seq: record.sequence,
            updated_at: record.updated_at,
        }
    }
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(pull))
}

#[utoipa::path(
    post, path = "/api/v1/sync", tag = "integrations",
    operation_id = "syncTaskiesPlanning",
    security(("bearerAuth" = [])),
    params(("X-Taskies-Link" = String, Header, description = "Set to 1 on every peer request")),
    request_body = SyncRequest,
    responses(
        (status = 200, description = "Taskies-format owner-scoped planning records", body = SyncResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Taskies links are disabled or the marker is missing", body = ErrorResponse),
        (status = 422, description = "Taskies reference writes are not enabled", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn pull(
    State(state): State<AppState>,
    caller: Caller,
    browser: Option<Extension<BrowserRequest>>,
    headers: HeaderMap,
    JsonBody(request): JsonBody<SyncRequest>,
) -> Result<Json<SyncResponse>, HttpError> {
    gate(
        state.config.taskies_links_enabled,
        browser.is_some(),
        &headers,
    )?;
    let after = cursor(request.cursor)?;
    if let Some(project) = request.labels_project_id {
        if !request.push.is_empty()
            || request.project_id.is_some()
            || request.task_id.is_some()
            || request.paired_create.is_some()
            || request.paired_deletion_state.is_some()
            || request.paired_time.is_some()
            || request.paired_label.is_some()
        {
            return Err(
                DomainError::validation("Read one project's available labels by itself.").into(),
            );
        }
        if !state.config.taskies_reference_writes_enabled {
            return Err(DomainError::business_rule(
                "Taskies label links are disabled.",
                "TASKIES_LABEL_DISABLED",
            )
            .into());
        }
        return Ok(Json(
            state
                .taskies
                .pull_labels(caller.user_id, after, project)
                .await?
                .into(),
        ));
    }
    if let Some(label) = request.paired_label {
        if after != 0
            || !request.push.is_empty()
            || request.project_id.is_some()
            || request.task_id.is_some()
            || request.paired_create.is_some()
            || request.paired_deletion_state.is_some()
            || request.paired_time.is_some()
        {
            return Err(
                DomainError::validation("Send one Taskies label link edit by itself.").into(),
            );
        }
        if !state.config.taskies_reference_writes_enabled {
            return Err(DomainError::business_rule(
                "Taskies label links are disabled.",
                "TASKIES_LABEL_DISABLED",
            )
            .into());
        }
        let kind = if label.assign_project_id.is_some() {
            "tasks"
        } else {
            "labels"
        };
        let accepted = state
            .taskies
            .pair_label(caller.user_id, label.try_into()?)
            .await?;
        return Ok(Json(SyncResponse {
            cursor: accepted.sequence,
            accepted: vec![WireAccepted {
                kind,
                id: accepted.id,
                seq: accepted.sequence,
            }],
            rejected: Vec::new(),
            pull: Vec::new(),
            more: false,
        }));
    }
    if let Some(time) = request.paired_time {
        if after != 0
            || !request.push.is_empty()
            || request.project_id.is_some()
            || request.task_id.is_some()
            || request.paired_create.is_some()
            || request.paired_deletion_state.is_some()
        {
            return Err(DomainError::validation("Send one Taskies time import by itself.").into());
        }
        if !state.config.taskies_reference_writes_enabled {
            return Err(DomainError::business_rule(
                "Taskies time import is disabled.",
                "TASKIES_TIME_DISABLED",
            )
            .into());
        }
        let accepted = state
            .taskies
            .import_time(caller.user_id, time.try_into()?)
            .await?;
        return Ok(Json(SyncResponse {
            cursor: accepted.sequence,
            accepted: vec![accepted.into()],
            rejected: Vec::new(),
            pull: Vec::new(),
            more: false,
        }));
    }
    if let Some(project) = request.project_preview()? {
        let page = state
            .taskies
            .pull_project(caller.user_id, after, project, request.task_id)
            .await?;
        return Ok(Json(page.into()));
    }
    let deletion_requested = request.paired_deletion_state.is_some()
        || request
            .push
            .iter()
            .any(|change| change.deletion_for.is_some());
    if deletion_requested
        && !(state.config.taskies_task_deletions_enabled
            && state.config.taskies_reference_writes_enabled)
    {
        return Err(HttpError::Status {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: "Taskies deletion sync is disabled on this server.",
            code: "TASKIES_DELETION_DISABLED",
        });
    }
    if let Some(target) = request.paired_deletion_state {
        if after != 0
            || !request.push.is_empty()
            || request.task_id.is_some()
            || request.paired_create.is_some()
        {
            return Err(
                DomainError::validation("Read one paired deletion state by itself.").into(),
            );
        }
        let reference = AppLink::new(LinkApp::Taskies, target.server, target.id)?;
        let page = state
            .taskies
            .paired_deletion_state(caller.user_id, target.task_id, &reference)
            .await?;
        return Ok(Json(page.into()));
    }
    if let Some(create) = request.paired_create {
        if !(state.config.taskies_task_creates_enabled
            && state.config.taskies_reference_writes_enabled)
        {
            return Err(HttpError::Status {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                message: "Creating tasks from Taskies is disabled on this server.",
                code: "TASKIES_CREATE_DISABLED",
            });
        }
        if after != 0 || !request.push.is_empty() || request.task_id.is_some() {
            return Err(
                DomainError::validation("Send one selected Taskies creation by itself.").into(),
            );
        }
        let create = create.bind(caller.user_id)?;
        let accepted = state.taskies.create_task(caller.user_id, create).await?;
        return Ok(Json(SyncResponse {
            cursor: accepted.sequence,
            accepted: vec![accepted.into()],
            rejected: Vec::new(),
            pull: Vec::new(),
            more: false,
        }));
    }
    if request.push.is_empty() {
        let page = match request.task_id {
            Some(task) => state.taskies.pull_task(caller.user_id, after, task).await?,
            None => state.taskies.pull(caller.user_id, after).await?,
        };
        return Ok(Json(page.into()));
    }
    let task = request.task_id;
    let writes = request.writes(state.config.taskies_reference_writes_enabled)?;
    let task =
        task.ok_or_else(|| DomainError::validation("Select the Milestones task to link."))?;
    let result = state
        .taskies
        .push_references(caller.user_id, after, writes, Some(task))
        .await?;
    Ok(Json(result.into()))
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

impl SyncRequest {
    fn project_preview(&self) -> Result<Option<Uuid>, DomainError> {
        if self.project_id.is_some()
            && (!self.push.is_empty()
                || self.paired_create.is_some()
                || self.paired_deletion_state.is_some())
        {
            return Err(DomainError::validation("A project preview is read-only."));
        }
        Ok(self.project_id)
    }

    fn writes(self, enabled: bool) -> Result<Vec<ReferencePush>, HttpError> {
        if !enabled {
            return Err(HttpError::Status {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                message: "Taskies reference writes are disabled on this server.",
                code: "TASKIES_LINK_READ_ONLY",
            });
        }
        Ok(self
            .push
            .into_iter()
            .map(ReferencePush::try_from)
            .collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests;
