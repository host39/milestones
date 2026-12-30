//! Owner-scoped planning projection and optional reciprocal reference writes.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::{Extension, Json};
use milestones_contracts::ErrorResponse;
use milestones_core::domains::taskies::{
    Accepted, Kind, MAX_SEQUENCE, PairedTaskCreate, PlanningField, PullPage, PullRecord,
    ReferencePush, Rejected, SyncPage, cursor,
};
use milestones_core::{AppLink, DomainError, LinkApp};
use milestones_database::repositories::with_taskies_edit;
use milestones_device::{TaskiesChange, TaskiesScope};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::{Builder, Uuid, Variant, Version};

use crate::hosted::hosted_fault;
use crate::{AppConfig, AppState, BrowserRequest};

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

impl ReferenceTarget {
    fn link(self) -> Result<AppLink, DomainError> {
        AppLink::new(LinkApp::Taskies, self.server, self.id)
    }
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
            completion_for: push.completion_for.map(ReferenceTarget::link).transpose()?,
            title_for: push.title_for.map(ReferenceTarget::link).transpose()?,
            notes_for: push.notes_for.map(ReferenceTarget::link).transpose()?,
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
            deletion_for: push.deletion_for.map(ReferenceTarget::link).transpose()?,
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
    /// A selected linked task after the accepted edit, separate from the pull page.
    #[serde(skip_serializing_if = "Option::is_none")]
    committed: Option<WireRecord>,
}

impl WireAccepted {
    fn new(kind: &'static str, value: Accepted) -> Self {
        Self {
            kind,
            id: value.id,
            seq: value.sequence,
            committed: value.committed.map(|record| (*record).into()),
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

impl SyncResponse {
    fn sync(kind: &'static str, result: SyncPage) -> Self {
        Self {
            accepted: result
                .accepted
                .into_iter()
                .map(|value| WireAccepted::new(kind, value))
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
    let owner = caller.user_id;
    if !state.encryption.server_can_open(owner).await? {
        return Err(unavailable("TASKIES_LINK_UNAVAILABLE"));
    }
    let flags = &state.config;
    let writes = flags.taskies_reference_writes_enabled;
    let action = match request.action()? {
        SyncAction::Labels(project) => {
            require(
                writes,
                "Taskies label links are disabled.",
                "TASKIES_LABEL_DISABLED",
            )?;
            Operation::Read(TaskiesScope::Labels(project), None)
        }
        SyncAction::Project(project, task) => {
            Operation::Read(TaskiesScope::Project(project, task), None)
        }
        SyncAction::Pull(task) => {
            Operation::Read(task.map_or(TaskiesScope::Account, TaskiesScope::Task), None)
        }
        SyncAction::PairLabel(label) => {
            require(
                writes,
                "Taskies label links are disabled.",
                "TASKIES_LABEL_DISABLED",
            )?;
            Operation::Write(TaskiesChange::Label(label.try_into()?))
        }
        SyncAction::ImportTime(time) => {
            require(
                writes,
                "Taskies time import is disabled.",
                "TASKIES_TIME_DISABLED",
            )?;
            let mut input = milestones_core::domains::taskies::TimeImport::try_from(time)?;
            input.validate()?;
            Operation::Write(TaskiesChange::Time(input))
        }
        SyncAction::DeletionState(target) => {
            require_deletions(flags)?;
            let reference = AppLink::new(LinkApp::Taskies, target.server, target.id)?;
            Operation::Read(TaskiesScope::Task(target.task_id), Some(reference))
        }
        SyncAction::Create(create) => {
            require(
                writes && flags.taskies_task_creates_enabled,
                "Creating tasks from Taskies is disabled on this server.",
                "TASKIES_CREATE_DISABLED",
            )?;
            Operation::Write(TaskiesChange::Create(create.bind(owner)?))
        }
        SyncAction::Push(changes, task) => {
            if changes.iter().any(|change| change.deletion_for.is_some()) {
                require_deletions(flags)?;
            }
            Operation::Write(TaskiesChange::Push(references(changes, writes)?, task))
        }
    };
    let hosted = Arc::clone(&state.hosted);
    let encryption = Arc::clone(&state.encryption);
    let (reason, permission) = match &action {
        Operation::Read(..) => (
            "milestones.taskies.pull",
            hosted.owner_read(caller, headers)?,
        ),
        Operation::Write(_) => (
            "milestones.taskies.write",
            hosted.owner_write(caller, headers)?,
        ),
    };
    hosted
        .run(state, owner, reason, permission, async move |engine| {
            let (outcome, committed) = match action {
                Operation::Read(scope, deletion) => {
                    (engine.taskies_read(scope, deletion.as_ref()), None)
                }
                Operation::Write(change) => {
                    let before = encryption.taskies_positions(owner).await?;
                    let write = engine.taskies_write(after, &before, &change);
                    let (result, committed) = match change.selected_edit() {
                        Some(id) => with_taskies_edit(owner, id, &before, write).await,
                        None => (write.await, None),
                    };
                    match result {
                        Ok(outcome) => (outcome, committed),
                        Err(milestones_client::Fault::Domain(error)) => return Err(error.into()),
                        Err(fault) => return Err(hosted_fault(fault).await),
                    }
                }
            };
            let kind = outcome.accepted_kind();
            let mut feed = encryption.taskies_positions(owner).await?;
            feed.committed = committed;
            let sync = engine.taskies_response(after, &feed, outcome).await?;
            Ok(Json(SyncResponse::sync(kind, sync)))
        })
        .await
}

enum Operation {
    Read(TaskiesScope, Option<AppLink>),
    Write(TaskiesChange),
}

fn unavailable(code: &'static str) -> HttpError {
    HttpError::Status {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        message: "This Taskies operation is unavailable with the account’s current link and vault settings.",
        code,
    }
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

fn require(enabled: bool, message: &'static str, code: &'static str) -> Result<(), HttpError> {
    if !enabled {
        return Err(HttpError::Status {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message,
            code,
        });
    }
    Ok(())
}

fn require_deletions(config: &AppConfig) -> Result<(), HttpError> {
    require(
        config.taskies_task_deletions_enabled && config.taskies_reference_writes_enabled,
        "Taskies deletion sync is disabled on this server.",
        "TASKIES_DELETION_DISABLED",
    )
}

fn references(changes: Vec<WirePush>, enabled: bool) -> Result<Vec<ReferencePush>, HttpError> {
    require(
        enabled,
        "Taskies reference writes are disabled on this server.",
        "TASKIES_LINK_READ_ONLY",
    )?;
    let changes = changes.into_iter().map(ReferencePush::try_from);
    Ok(changes.collect::<Result<_, _>>()?)
}

/// What one request asks for. Everything but a plain pull or push comes by itself.
enum SyncAction {
    Labels(Uuid),
    PairLabel(WireLabel),
    ImportTime(WireTimeImport),
    Project(Uuid, Option<Uuid>),
    DeletionState(DeletionTarget),
    Create(WireCreate),
    Pull(Option<Uuid>),
    Push(Vec<WirePush>, Option<Uuid>),
}

impl SyncRequest {
    fn action(self) -> Result<SyncAction, DomainError> {
        let asked = [
            self.labels_project_id.is_some(),
            self.paired_label.is_some(),
            self.paired_time.is_some(),
            self.project_id.is_some(),
            self.paired_deletion_state.is_some(),
            self.paired_create.is_some(),
            !self.push.is_empty(),
        ];
        let alone = asked.into_iter().filter(|asked| *asked).count() == 1;
        let single = alone && self.task_id.is_none() && self.cursor == 0;
        let only = |ok: bool, action: SyncAction, message: &'static str| {
            ok.then_some(action)
                .ok_or_else(|| DomainError::validation(message))
        };
        if let Some(project) = self.labels_project_id {
            return only(
                alone && self.task_id.is_none(),
                SyncAction::Labels(project),
                "Read one project's available labels by itself.",
            );
        }
        if let Some(label) = self.paired_label {
            let message = "Send one Taskies label link edit by itself.";
            return only(single, SyncAction::PairLabel(label), message);
        }
        if let Some(time) = self.paired_time {
            let message = "Send one Taskies time import by itself.";
            return only(single, SyncAction::ImportTime(time), message);
        }
        if let Some(project) = self.project_id {
            let action = SyncAction::Project(project, self.task_id);
            return only(alone, action, "A project preview is read-only.");
        }
        if let Some(target) = self.paired_deletion_state {
            let message = "Read one paired deletion state by itself.";
            return only(single, SyncAction::DeletionState(target), message);
        }
        if let Some(create) = self.paired_create {
            let message = "Send one selected Taskies creation by itself.";
            return only(single, SyncAction::Create(create), message);
        }
        Ok(if self.push.is_empty() {
            SyncAction::Pull(self.task_id)
        } else {
            SyncAction::Push(self.push, self.task_id)
        })
    }
}

#[cfg(test)]
mod tests;
