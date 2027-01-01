//! Encrypted accounts (ADR-006). The server checks who may change a record and which key sealed
//! it. Everything else happens on a device that has the key.

mod backup;
mod files;

use std::collections::BTreeMap;

use axum::extract::rejection::QueryRejection;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use milestones_contracts::sealed::{
    ArchiveOperationDto, EnvelopeDto, FindPersonRequest, IdDto, InviteToSpaceRequest, NamesRequest,
    PersonDto, ReadRecordsRequest, SaveSealedRequest, SaveSpaceRequest, SavedRecordsDto,
    SavedSpaceDto, SealedChangeDto, SealedRecordDto, SpaceDto, SpaceInvitationDto, SpaceMemberDto,
    SpacePositionDto, SpaceRecordsDto, SpaceTargetDto, SpacesDto,
};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, MemberRoleRequest, SharedKindDto,
};
use milestones_core::domains::sealed::{
    BackupAudit, BackupMerge, BackupTransfer, MAX_CHANGES, ObservedAccount, RecordKind, Sealed,
    SealedChange, SealedRecord, SpaceChanges, SpacePosition, SpaceScope,
};
use milestones_core::{DomainError, DomainResult, NewMember};
use milestones_database::repositories::PgSealedRepository;
use milestones_middleware::{Caller, HttpError, JsonBody, Person, deadline};
use milestones_planning::check_expected_owner;
use milestones_planning::input::{AccountId, ResourceId};
use milestones_planning::sharing::{role, role_dto};
use rsauth::AuthUser;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::sealed::SharingAsker;

/// Enough for the most changes at a usual size, or for a few of the largest.
pub(crate) const MAX_BODY: usize = 16 * 1024 * 1024;
/// Shown for an account that was deleted while the request ran.
const UNKNOWN: &str = "Unknown";

/// Requests of an ordinary size.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(spaces))
        .routes(routes!(invitations, decline_all))
        .routes(routes!(save_space, delete_space))
        .routes(routes!(find_person))
        .routes(routes!(names))
        .routes(routes!(invite))
        .routes(routes!(set_role, remove_member))
        .routes(routes!(accept, decline))
        .routes(routes!(records))
        .route_layer(from_fn(deadline))
        .route_layer(from_fn(check_expected_owner))
}

/// Records and files, which can be large.
pub fn uploads() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(save))
        .route_layer(DefaultBodyLimit::max(MAX_BODY))
        .route_layer(from_fn(deadline))
        .merge(backup::router())
        .merge(files::router())
        .route_layer(from_fn(check_expected_owner))
}

fn details<T>(data: T) -> Json<DetailsResponse<T>> {
    Json(DetailsResponse { data })
}

type People = BTreeMap<Uuid, Person>;

fn person(people: &People, id: Uuid) -> PersonDto {
    let known = people.get(&id);
    PersonDto {
        id,
        name: known.map_or(UNKNOWN, |person| &person.name).to_owned(),
        username: known.map(|person| person.username.clone()),
    }
}

fn target(scope: SpaceScope) -> Option<SpaceTargetDto> {
    match scope {
        SpaceScope::Account => None,
        SpaceScope::Goal(id) => Some(SpaceTargetDto {
            kind: SharedKindDto::Goal,
            id,
            goal_id: None,
        }),
        SpaceScope::Project { id, goal } => Some(SpaceTargetDto {
            kind: SharedKindDto::Project,
            id,
            goal_id: goal,
        }),
    }
}

fn record(record: SealedRecord) -> SealedRecordDto {
    SealedRecordDto {
        cached_history: None,
        kind: record.kind.as_str().to_owned(),
        id: record.id,
        version: record.version,
        seq: record.seq,
        content: EnvelopeDto {
            kid: record.content.kid,
            sealed: record.content.data,
        },
        removed: record.removed,
        file_id: record.file,
    }
}

fn kind(name: &str) -> DomainResult<RecordKind> {
    name.parse()
        .map_err(|_| DomainError::validation("Use a known kind of record.").with_field("kind"))
}

fn envelope(content: EnvelopeDto) -> DomainResult<Sealed> {
    Sealed::new(content.kid, content.sealed)
}

pub(crate) fn change(input: SealedChangeDto) -> DomainResult<SealedChange> {
    Ok(SealedChange {
        space: input.space_id,
        expected_seq: input.expected_seq,
        history: Some(input.history),
        kind: kind(&input.kind)?,
        id: input.id,
        version: input.version,
        content: envelope(input.content)?,
        removed: input.removed,
        file: input.file_id,
    })
}

/// The spaces the account can open and who is in them.
#[utoipa::path(
    get, path = "/api/v1/sealed/spaces", tag = "encryption", operation_id = "listSpaces",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, body = DetailsResponse<SpacesDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "VAULT_MISSING", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn spaces(
    State(state): State<AppState>,
    caller: Caller,
    hosted: Option<Extension<crate::hosted::HostedRead>>,
) -> Result<Json<DetailsResponse<SpacesDto>>, HttpError> {
    state.encryption.initialize_account(caller.user_id).await?;
    let service = &state.encryption.service;
    let mut spaces = service.spaces(caller.user_id).await?;
    if hosted.is_some() {
        spaces.retain(|space| space.owner == caller.user_id);
    }
    let members = service.members(&spaces).await?;
    let people = state
        .people
        .known(
            spaces
                .iter()
                .map(|space| space.owner)
                .chain(members.iter().map(|member| member.account)),
        )
        .await?;
    let mut data = SpacesDto {
        spaces: spaces
            .into_iter()
            .map(|space| SpaceDto {
                id: space.id,
                owner: person(&people, space.owner),
                target: target(space.scope),
                role: role_dto(space.role),
                history: space.history,
                previous_history: space.previous_history,
                restore_seq: space.restore_seq,
                seq: space.seq,
                members: Vec::new(),
            })
            .collect(),
    };
    for member in members {
        let Some(space) = data
            .spaces
            .iter_mut()
            .find(|space| space.id == member.space)
        else {
            continue;
        };
        let joined = member.invited_as.is_none();
        space.members.push(SpaceMemberDto {
            role: role_dto(member.role),
            joined,
            inherited: member.inherited,
            person: match member.invited_as {
                None => person(&people, member.account),
                Some(name) => PersonDto {
                    id: member.account,
                    name,
                    username: None,
                },
            },
        });
    }
    Ok(details(data))
}

/// Pending invitations, oldest first. Never includes a planning record.
#[utoipa::path(
    get, path = "/api/v1/sealed/invitations", tag = "encryption", operation_id = "listSpaceInvitations",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, body = ListResponse<SpaceInvitationDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "VAULT_MISSING", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn invitations(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ListResponse<SpaceInvitationDto>>, HttpError> {
    let service = &state.encryption.service;
    service.require_initialized(caller.user_id).await?;
    let invitations = service.invitations(caller.user_id).await?;
    let people = state
        .people
        .known(invitations.iter().map(|invitation| invitation.space.owner))
        .await?;
    let items: Vec<_> = invitations
        .into_iter()
        .filter_map(|invitation| {
            Some(SpaceInvitationDto {
                space_id: invitation.space.id,
                target: target(invitation.space.scope)?,
                owner: person(&people, invitation.space.owner),
                role: role_dto(invitation.space.role),
                title: invitation.title.map(|title| EnvelopeDto {
                    kid: title.kid,
                    sealed: title.data,
                }),
            })
        })
        .collect();
    Ok(Json(ListResponse {
        total: items.len() as u64,
        items,
    }))
}

/// Tells that a goal or project has a key of its own, the one of an RSAuth group that the caller
/// manages, or that a project moved to another goal.
#[utoipa::path(
    put, path = "/api/v1/sealed/spaces/{spaceId}", tag = "encryption", operation_id = "saveSpace",
    security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path, description = "The ID of the group")),
    request_body = SaveSpaceRequest,
    responses(
        (status = 200, description = "Saved with its current history", body = DetailsResponse<SavedSpaceDto>),
        (status = 400, description = "A goal cannot be in a goal", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "The caller does not manage this group", body = ErrorResponse),
        (status = 409, description = "The goal or project has another space, SEALED_HISTORY_CHANGED or VAULT_MISSING", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn save_space(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    JsonBody(input): JsonBody<SaveSpaceRequest>,
) -> Result<Json<DetailsResponse<SavedSpaceDto>>, HttpError> {
    let scope = match (input.target.kind, input.target.goal_id) {
        (SharedKindDto::Goal, None) => SpaceScope::Goal(input.target.id),
        (SharedKindDto::Goal, Some(_)) => {
            return Err(DomainError::validation("A goal cannot be in a goal.")
                .with_field("goalId")
                .into());
        }
        (SharedKindDto::Project, goal) => SpaceScope::Project {
            id: input.target.id,
            goal,
        },
    };
    let encryption = &state.encryption;
    encryption
        .service
        .require_initialized(caller.user_id)
        .await?;
    let _keys = encryption.gate.lock([caller.user_id, id], false).await?;
    encryption.require_manager(caller.user_id, id).await?;
    let history = encryption
        .service
        .save_space(
            ObservedAccount {
                id: caller.user_id,
                history: input.account_history,
            },
            id,
            scope,
        )
        .await?;
    tracing::info!(user_id = %caller.user_id, space_id = %id, "api.sealed.space.saved");
    Ok(details(SavedSpaceDto { history }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AccountHistory {
    /// The caller's private history from GET /api/v1/sealed/spaces.
    account_history: Uuid,
}

fn observed(
    id: Uuid,
    query: Result<Query<AccountHistory>, QueryRejection>,
) -> DomainResult<ObservedAccount> {
    let Query(page) = query.map_err(|_| {
        DomainError::validation("Send the private space history.").with_field("accountHistory")
    })?;
    Ok(ObservedAccount {
        id,
        history: page.account_history,
    })
}

/// Ends the sharing of a goal or project, once its records are back in the account's own space.
#[utoipa::path(
    delete, path = "/api/v1/sealed/spaces/{spaceId}", tag = "encryption",
    operation_id = "deleteSpace", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), AccountHistory),
    responses(
        (status = 204, description = "Deleted, and its group with it"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The caller is not the owner", body = ErrorResponse),
        (status = 404, description = "No such space", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 422, description = "SPACE_NOT_EMPTY", body = ErrorResponse)
    )
)]
async fn delete_space(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    query: Result<Query<AccountHistory>, QueryRejection>,
) -> Result<StatusCode, HttpError> {
    state
        .encryption
        .service
        .delete_space(observed(caller.user_id, query)?, id)
        .await?;
    state.encryption.remove_group(id).await?;
    tracing::info!(user_id = %caller.user_id, space_id = %id, "api.sealed.space.deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// The records that changed after the requested positions, grouped in request order.
#[utoipa::path(
    post, path = "/api/v1/sealed/records", tag = "encryption",
    operation_id = "readSealedRecords", security(("bearerAuth" = [])),
    request_body = ReadRecordsRequest,
    responses(
        (status = 200, body = ListResponse<SpaceRecordsDto>),
        (status = 400, description = "Invalid spaces or positions", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn records(
    State(state): State<AppState>,
    caller: Caller,
    hosted: Option<Extension<crate::hosted::HostedRead>>,
    JsonBody(input): JsonBody<ReadRecordsRequest>,
) -> Result<Json<ListResponse<SpaceRecordsDto>>, HttpError> {
    let asked: Vec<_> = input
        .spaces
        .into_iter()
        .map(|position| (position.id, position.after))
        .collect();
    let items: Vec<_> = state
        .encryption
        .service
        .records(caller.user_id, &asked, hosted.is_some())
        .await?
        .into_iter()
        .map(|(space_id, records)| SpaceRecordsDto {
            space_id,
            records: records.into_iter().map(record).collect(),
        })
        .collect();
    Ok(Json(ListResponse {
        total: items.len() as u64,
        items,
    }))
}

fn saved_records(positions: Vec<SpacePosition>) -> Json<DetailsResponse<SavedRecordsDto>> {
    details(SavedRecordsDto {
        spaces: positions
            .into_iter()
            .map(|SpacePosition { id, history, seq }| SpacePositionDto { id, history, seq })
            .collect(),
        groups: None,
    })
}

/// Saves sealed records, all of them or none.
#[utoipa::path(
    post, path = "/api/v1/sealed/changes", tag = "encryption", operation_id = "saveSealedRecords",
    security(("bearerAuth" = [])),
    request_body = SaveSealedRequest,
    responses(
        (status = 200, description = "Saved records and their committed space positions", body = DetailsResponse<SavedRecordsDto>),
        (status = 400, description = "Invalid record", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The role does not allow one of the changes", body = ErrorResponse),
        (status = 404, description = "No such space", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore, SEALED_CONFLICT for a stale version or shared space position, ENCRYPTION_KEY_REPLACED for another key than the current one", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "FILE_MISSING, RECORD_ID_RESERVED or SEALED_QUOTA_EXCEEDED", body = ErrorResponse),
        (status = 503, description = "This server does not offer encryption", body = ErrorResponse)
    )
)]
async fn save(
    State(state): State<AppState>,
    caller: Caller,
    user: Option<Extension<AuthUser>>,
    JsonBody(input): JsonBody<SaveSealedRequest>,
) -> Result<Response, HttpError> {
    if input.archive.is_some() || input.transfer.is_some() || input.replacement.is_some() {
        return Err(
            DomainError::validation("Use the backup restore route for a backup.")
                .with_field("changes")
                .into(),
        );
    }
    if input.sharing.is_some() {
        let user = user.as_ref().ok_or_else(crate::hosted::write_required)?;
        return sharing_save(
            &state,
            caller.user_id,
            SharingAsker::Person(user.principal()),
            input,
            MAX_CHANGES,
            None,
        )
        .await;
    }
    let changes = input
        .changes
        .into_iter()
        .map(change)
        .collect::<DomainResult<Vec<_>>>()?;
    let encryption = &state.encryption;
    let spaces = encryption.service.check(caller.user_id, &changes).await?;
    let _keys = encryption.guard_records(caller.user_id, &spaces).await?;
    encryption
        .admit_account_records(caller.user_id, &changes)
        .await?;
    let positions = encryption
        .service
        .push(caller.user_id, &spaces, &changes)
        .await?;
    Ok(saved_records(positions).into_response())
}

pub(crate) async fn sharing_save(
    state: &AppState,
    account: Uuid,
    asker: SharingAsker<'_>,
    input: SaveSealedRequest,
    limit: usize,
    audit: Option<BackupAudit>,
) -> Result<Response, HttpError> {
    let invalid = || {
        DomainError::validation("Send one sharing change with its records.").with_field("sharing")
    };
    if input.changes.len() > limit || input.replacement.is_some() {
        return Err(invalid().into());
    }
    let archive = match (input.archive, audit, input.transfer) {
        (None, None, None) => None,
        (Some(ArchiveOperationDto::Merge), Some(audit), transfer) => Some(BackupMerge {
            transfer: transfer
                .map(|transfer| BackupTransfer::checked(transfer.sources, transfer.destinations))
                .transpose()?,
            audit,
        }),
        _ => return Err(invalid().into()),
    };
    let input_rows = input.sharing.ok_or_else(invalid)?;
    let batch = input_rows
        .groups
        .map(|value| {
            serde_json::from_value::<rsauth::contracts::SharingChangesRequest>(value).map_err(
                |_| DomainError::validation("Invalid sharing request.").with_field("groups"),
            )
        })
        .transpose()?;
    let placed = input_rows
        .spaces
        .into_iter()
        .map(|space| {
            let scope = match (space.target.kind, space.target.goal_id) {
                (SharedKindDto::Goal, None) => SpaceScope::Goal(space.target.id),
                (SharedKindDto::Goal, Some(_)) => return Err(invalid()),
                (SharedKindDto::Project, goal) => SpaceScope::Project {
                    id: space.target.id,
                    goal,
                },
            };
            Ok((scope, space.history))
        })
        .collect::<DomainResult<_>>()?;
    let invited = input_rows
        .invited
        .into_iter()
        .map(|offer| {
            let member = NewMember {
                account: offer.account_id,
                role: role(offer.role),
                invited_as: offer.invited_as,
            };
            Ok((
                offer.space_id,
                member,
                offer.title.map(envelope).transpose()?,
            ))
        })
        .collect::<DomainResult<_>>()?;
    let rows = SpaceChanges {
        account_history: input_rows.account_history,
        placed,
        ended: input_rows
            .ended
            .into_iter()
            .map(|space| (space.id, space.history, space.seq))
            .collect(),
        invited,
        removed: input_rows
            .removed
            .into_iter()
            .map(|person| (person.space_id, person.account_id))
            .collect(),
    };
    let changes = input
        .changes
        .into_iter()
        .map(change)
        .collect::<DomainResult<Vec<_>>>()?;
    let saved = state
        .encryption
        .save_sharing(account, asker, &rows, &changes, batch, archive.as_ref())
        .await?;
    Ok(details(saved).into_response())
}

/// Finds the account to invite, so that the owner can check its key first.
#[utoipa::path(
    post, path = "/api/v1/sealed/people", tag = "encryption", operation_id = "findPerson",
    security(("bearerAuth" = [])),
    request_body = FindPersonRequest,
    responses(
        (status = 200, body = DetailsResponse<IdDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "VAULT_MISSING", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 422, description = "ACCOUNT_NOT_FOUND", body = ErrorResponse),
        (status = 429, description = "INVITE_RATE_LIMITED: too many lookups in a short time", body = ErrorResponse)
    )
)]
async fn find_person(
    State(state): State<AppState>,
    caller: Caller,
    JsonBody(input): JsonBody<FindPersonRequest>,
) -> Result<Json<DetailsResponse<IdDto>>, HttpError> {
    let service = &state.encryption.service;
    service.require_initialized(caller.user_id).await?;
    service.count_lookup(caller.user_id)?;
    let id = state
        .people
        .find(input.account.trim())
        .await?
        .ok_or_else(|| {
            DomainError::business_rule(
                "No account here has this username or email address.",
                "ACCOUNT_NOT_FOUND",
            )
        })?;
    Ok(details(IdDto { id }))
}

/// Names for the caller and people who have access to one of the same spaces.
#[utoipa::path(
    post, path = "/api/v1/sealed/names", tag = "encryption", operation_id = "listNames",
    security(("bearerAuth" = [])),
    request_body = NamesRequest,
    responses(
        (status = 200, description = "Visible account names", body = ListResponse<PersonDto>),
        (status = 400, description = "Too many accounts", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "VAULT_MISSING", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn names(
    State(state): State<AppState>,
    caller: Caller,
    JsonBody(input): JsonBody<NamesRequest>,
) -> Result<Json<ListResponse<PersonDto>>, HttpError> {
    if input.accounts.len() > MAX_CHANGES {
        let error = DomainError::validation(format!("Send at most {MAX_CHANGES} accounts."));
        return Err(error.with_field("accounts").into());
    }
    let visible = state
        .encryption
        .service
        .visible_names(caller.user_id, &input.accounts)
        .await?;
    let people = state.people.known(visible).await?;
    let items: Vec<PersonDto> = people.keys().map(|id| person(&people, *id)).collect();
    Ok(Json(ListResponse {
        total: items.len() as u64,
        items,
    }))
}

/// Invites an account, which gets access once it accepts.
#[utoipa::path(
    post, path = "/api/v1/sealed/spaces/{spaceId}/members", tag = "encryption",
    operation_id = "inviteToSpace", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), AccountHistory),
    request_body = InviteToSpaceRequest,
    responses(
        (status = 204, description = "Invited"),
        (status = 400, description = "Unknown role, or the caller's own account", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The caller is not the owner", body = ErrorResponse),
        (status = 404, description = "No such space", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 422, description = "MEMBER_KEY_UNAVAILABLE, ALREADY_MEMBER, TOO_MANY_MEMBERS or TOO_MANY_INVITATIONS", body = ErrorResponse),
        (status = 429, description = "INVITE_RATE_LIMITED", body = ErrorResponse)
    )
)]
async fn invite(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    query: Result<Query<AccountHistory>, QueryRejection>,
    JsonBody(input): JsonBody<InviteToSpaceRequest>,
) -> Result<StatusCode, HttpError> {
    let member = NewMember {
        account: input.account_id,
        role: role(input.role),
        invited_as: input.invited_as.trim().to_owned(),
    };
    state
        .encryption
        .service
        .invite(
            observed(caller.user_id, query)?,
            id,
            member,
            input.title.map(envelope).transpose()?,
        )
        .await?;
    tracing::info!(user_id = %caller.user_id, member_id = %input.account_id, space_id = %id, "api.sealed.member.invited");
    Ok(StatusCode::NO_CONTENT)
}

/// Changes what a member may do.
#[utoipa::path(
    patch, path = "/api/v1/sealed/spaces/{spaceId}/members/{accountId}", tag = "encryption",
    operation_id = "setSpaceRole", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), ("accountId" = Uuid, Path), AccountHistory),
    request_body = MemberRoleRequest,
    responses(
        (status = 204, description = "Changed"),
        (status = 400, description = "Unknown role", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The caller is not the owner", body = ErrorResponse),
        (status = 404, description = "No such space or member", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn set_role(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    query: Result<Query<AccountHistory>, QueryRejection>,
    AccountId(account): AccountId,
    JsonBody(input): JsonBody<MemberRoleRequest>,
) -> Result<StatusCode, HttpError> {
    let role = role(input.role);
    state
        .encryption
        .service
        .set_role(observed(caller.user_id, query)?, id, account, role)
        .await?;
    tracing::info!(user_id = %caller.user_id, member_id = %account, role = %role, "api.sealed.member.role-changed");
    Ok(StatusCode::NO_CONTENT)
}

/// Removes someone, or takes the caller out. The server refuses them at once, and the owner's
/// device then replaces the key.
#[utoipa::path(
    delete, path = "/api/v1/sealed/spaces/{spaceId}/members/{accountId}", tag = "encryption",
    operation_id = "removeSpaceMember", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), ("accountId" = Uuid, Path), AccountHistory),
    responses(
        (status = 204, description = "Removed"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "A member may only remove themselves", body = ErrorResponse),
        (status = 404, description = "No such space or member", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn remove_member(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    query: Result<Query<AccountHistory>, QueryRejection>,
    AccountId(account): AccountId,
    user: Option<Extension<AuthUser>>,
) -> Result<StatusCode, HttpError> {
    let observed = observed(caller.user_id, query)?;
    if account == caller.user_id {
        answer_space(&state, user, observed, id, SpaceAnswer::Leave).await?;
    } else {
        state
            .encryption
            .service
            .remove_member(observed, id, account)
            .await?;
    }
    tracing::info!(user_id = %caller.user_id, member_id = %account, space_id = %id, "api.sealed.member.removed");
    Ok(StatusCode::NO_CONTENT)
}

/// Joins a space.
#[utoipa::path(
    post, path = "/api/v1/sealed/spaces/{spaceId}/invitation", tag = "encryption",
    operation_id = "acceptSpace", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), AccountHistory),
    responses(
        (status = 204, description = "Joined"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "No open invitation", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn accept(
    State(state): State<AppState>,
    caller: Caller,
    user: Option<Extension<AuthUser>>,
    ResourceId(id): ResourceId,
    query: Result<Query<AccountHistory>, QueryRejection>,
) -> Result<StatusCode, HttpError> {
    answer_space(
        &state,
        user,
        observed(caller.user_id, query)?,
        id,
        SpaceAnswer::Accept,
    )
    .await?;
    tracing::info!(user_id = %caller.user_id, space_id = %id, "api.sealed.member.joined");
    Ok(StatusCode::NO_CONTENT)
}

/// Declines an open invitation.
#[utoipa::path(
    delete, path = "/api/v1/sealed/spaces/{spaceId}/invitation", tag = "encryption",
    operation_id = "declineSpace", security(("bearerAuth" = [])),
    params(("spaceId" = Uuid, Path), AccountHistory),
    responses(
        (status = 204, description = "Declined"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "No open invitation", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn decline(
    State(state): State<AppState>,
    caller: Caller,
    user: Option<Extension<AuthUser>>,
    ResourceId(id): ResourceId,
    query: Result<Query<AccountHistory>, QueryRejection>,
) -> Result<StatusCode, HttpError> {
    answer_space(
        &state,
        user,
        observed(caller.user_id, query)?,
        id,
        SpaceAnswer::Decline,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Declines every pending invitation in one transaction.
#[utoipa::path(
    delete, path = "/api/v1/sealed/invitations", tag = "encryption",
    operation_id = "declineAllSpaces", security(("bearerAuth" = [])),
    params(AccountHistory),
    responses(
        (status = 204, description = "Declined all pending invitations"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn decline_all(
    State(state): State<AppState>,
    caller: Caller,
    user: Option<Extension<AuthUser>>,
    query: Result<Query<AccountHistory>, QueryRejection>,
) -> Result<StatusCode, HttpError> {
    let account = observed(caller.user_id, query)?;
    let Extension(user) = user.ok_or(rsauth::AuthError::Unauthorized)?;
    let principal = user.principal();
    if principal.user_id.as_uuid() != account.id {
        return Err(rsauth::AuthError::Unauthorized.into());
    }
    let records = &state.encryption.records;
    let mut tx = records.begin_membership_write(account.id).await?;
    state
        .encryption
        .auth
        .sharing_on(&mut tx)
        .decline_all(principal)
        .await?;
    records
        .decline_all_sharing_invitations(&mut tx, account)
        .await?;
    PgSealedRepository::commit_sharing_write(tx).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Clone, Copy)]
enum SpaceAnswer {
    Accept,
    Decline,
    Leave,
}

async fn answer_space(
    state: &AppState,
    user: Option<Extension<AuthUser>>,
    account: ObservedAccount,
    space: Uuid,
    answer: SpaceAnswer,
) -> Result<(), HttpError> {
    use rsauth::{AuthError, GroupId};

    let Extension(user) = user.ok_or(AuthError::Unauthorized)?;
    let principal = user.principal();
    if principal.user_id.as_uuid() != account.id {
        return Err(AuthError::Unauthorized.into());
    }
    let records = &state.encryption.records;
    let mut tx = records.begin_membership_write(account.id).await?;
    let group = GroupId::from(space);
    {
        let mut sharing = state.encryption.auth.sharing_on(&mut tx);
        let result = match answer {
            SpaceAnswer::Accept => match sharing.accept(principal, group).await {
                Err(AuthError::NotFound { .. }) => sharing.rejoin(principal, group).await,
                result => result,
            },
            SpaceAnswer::Decline | SpaceAnswer::Leave => sharing.leave(principal, group).await,
        };
        if let Err(error) = result
            && !matches!(error, AuthError::NotFound { .. })
        {
            return Err(error.into());
        }
    }

    let changed = match answer {
        SpaceAnswer::Accept => {
            records
                .accept_sharing_invitation(&mut tx, account, space)
                .await?
        }
        SpaceAnswer::Decline => {
            records
                .decline_sharing_invitation(&mut tx, account, space)
                .await?
        }
        SpaceAnswer::Leave => records.leave_sharing_space(&mut tx, account, space).await?,
    };
    if !changed {
        let (entity, id) = match answer {
            SpaceAnswer::Leave => ("Member", account.id),
            SpaceAnswer::Accept | SpaceAnswer::Decline => ("Invitation", space),
        };
        return Err(DomainError::not_found(entity, id.to_string()).into());
    }
    PgSealedRepository::commit_sharing_write(tx).await?;
    Ok(())
}
