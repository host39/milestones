//! Who is in a goal or project, the caller's invitations, and what others share with the caller.
//! Members then use the ordinary goal, project and task routes (`routes/access.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::{Extension, Json};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, InvitationDto, InviteMemberRequest, ListResponse, MemberDto,
    MemberRoleRequest, RoleDto, SharedDto, SharedGoalDto, SharedKindDto, SharedProjectDto,
    UnavailableShareDto,
};
use milestones_core::{DomainError, DomainResult, NewMember, Role, Shared};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::Planning;
use crate::input::{AccountId, ResourceId};
use crate::{check_expected_owner, goals, projects};

/// Shown for an account that was deleted while the request ran.
const UNKNOWN: &str = "Unknown";

/// Private labels for one read on the unlocked device. Server requests have no such extension.
pub type SavedNames = Arc<HashMap<(Shared, Uuid), String>>;

pub fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new()
        .routes(routes!(list_goal, invite_goal))
        .routes(routes!(set_goal, remove_goal))
        .routes(routes!(list_project, invite_project))
        .routes(routes!(set_project, remove_project))
        .routes(routes!(invitations))
        .routes(routes!(accept))
        .routes(routes!(decline))
        .routes(routes!(shared))
        .route_layer(from_fn(check_expected_owner))
}

pub fn role(value: RoleDto) -> Role {
    match value {
        RoleDto::Viewer => Role::Viewer,
        RoleDto::Editor => Role::Editor,
        RoleDto::Owner => Role::Owner,
    }
}

pub fn role_dto(value: Role) -> RoleDto {
    match value {
        Role::Viewer => RoleDto::Viewer,
        Role::Editor => RoleDto::Editor,
        Role::Owner => RoleDto::Owner,
    }
}

fn response<T>(items: Vec<T>) -> Json<ListResponse<T>> {
    Json(ListResponse {
        total: items.len() as u64,
        items,
    })
}

async fn members(
    state: &Planning,
    caller: Caller,
    target: Shared,
    saved: Option<Extension<SavedNames>>,
) -> Result<Json<ListResponse<MemberDto>>, HttpError> {
    let members = state.sharing.members(caller.user_id, target).await?;
    let people = state
        .people
        .known(members.iter().map(|member| member.account))
        .await?;
    let items = members
        .into_iter()
        .map(|member| (people.get(&member.account), member))
        .map(|(person, member)| MemberDto {
            id: member.account.to_string(),
            saved_name: saved
                .as_ref()
                .and_then(|names| names.get(&(target, member.account)))
                .cloned(),
            username: person
                .filter(|_| member.invited_as.is_none())
                .map(|person| person.username.clone()),
            role: role_dto(member.role),
            joined: member.invited_as.is_none(),
            inherited: member.inherited,
            you: member.account == caller.user_id,
            name: member.invited_as.unwrap_or_else(|| {
                person
                    .map_or(UNKNOWN, |person| person.name.as_str())
                    .to_owned()
            }),
        })
        .collect();
    Ok(response(items))
}

async fn invite(
    state: &Planning,
    caller: Caller,
    target: Shared,
    input: InviteMemberRequest,
) -> Result<StatusCode, HttpError> {
    // Before the lookup, so only an owner learns whether an account exists.
    state.sharing.check_invite(caller.user_id, target).await?;
    let handle = input.account.trim();
    let account = state.people.find(handle).await?.ok_or_else(|| {
        DomainError::business_rule(
            "No account here has this username or email address.",
            "ACCOUNT_NOT_FOUND",
        )
    })?;
    let member = NewMember {
        account,
        role: role(input.role),
        invited_as: handle.to_owned(),
    };
    state.sharing.invite(caller.user_id, target, member).await?;
    tracing::info!(user_id = %caller.user_id, member_id = %account, kind = target.kind(), "api.sharing.invited");
    Ok(StatusCode::NO_CONTENT)
}

async fn set_role(
    state: &Planning,
    caller: Caller,
    target: Shared,
    account: Uuid,
    input: MemberRoleRequest,
) -> Result<StatusCode, HttpError> {
    let role = role(input.role);
    state
        .sharing
        .set_role(caller.user_id, target, account, role)
        .await?;
    tracing::info!(user_id = %caller.user_id, member_id = %account, role = %role, "api.sharing.role-changed");
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(
    state: &Planning,
    caller: Caller,
    target: Shared,
    account: Uuid,
) -> Result<StatusCode, HttpError> {
    state
        .sharing
        .remove(caller.user_id, target, account)
        .await?;
    tracing::info!(user_id = %caller.user_id, member_id = %account, kind = target.kind(), "api.sharing.removed");
    Ok(StatusCode::NO_CONTENT)
}

// Goals and projects share the same routes and differ only in the path.
macro_rules! member_routes {
    ($target:expr, $param:literal, $collection:literal, $item:literal,
     $list:ident, $invite:ident, $set:ident, $remove:ident) => {
        /// Everyone in it, the owner first. Only the owner sees open invitations.
        #[utoipa::path(
            get, path = $collection, tag = "sharing", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid")),
            responses(
                (status = 200, description = "The owner first, then the others", body = ListResponse<MemberDto>),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 404, description = "Not found, or the caller is not in it", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse)
            )
        )]
        async fn $list(
            State(state): State<Planning>,
            caller: Caller,
            ResourceId(id): ResourceId,
            saved: Option<Extension<SavedNames>>,
        ) -> Result<Json<ListResponse<MemberDto>>, HttpError> {
            members(&state, caller, $target(id), saved).await
        }

        /// Invites an account, which gets access once it accepts.
        #[utoipa::path(
            post, path = $collection, tag = "sharing", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid")),
            request_body = InviteMemberRequest,
            responses(
                (status = 204, description = "Invited"),
                (status = 400, description = "Unknown role, or the caller's own account", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 403, description = "The caller is not the owner", body = ErrorResponse),
                (status = 404, description = "Not found, or the caller is not in it", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse),
                (status = 422, description = "ACCOUNT_NOT_FOUND, ALREADY_MEMBER, TOO_MANY_MEMBERS or TOO_MANY_INVITATIONS", body = ErrorResponse),
                (status = 429, description = "INVITE_RATE_LIMITED: too many invitations in a short time", body = ErrorResponse)
            )
        )]
        async fn $invite(
            State(state): State<Planning>,
            caller: Caller,
            ResourceId(id): ResourceId,
            JsonBody(input): JsonBody<InviteMemberRequest>,
        ) -> Result<StatusCode, HttpError> {
            invite(&state, caller, $target(id), input).await
        }

        /// Changes what a member may do.
        #[utoipa::path(
            patch, path = $item, tag = "sharing", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid"), ("accountId" = String, Path, format = "uuid")),
            request_body = MemberRoleRequest,
            responses(
                (status = 204, description = "Changed"),
                (status = 400, description = "Unknown role", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 403, description = "The caller is not the owner", body = ErrorResponse),
                (status = 404, description = "No such goal, project or member", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse)
            )
        )]
        async fn $set(
            State(state): State<Planning>,
            caller: Caller,
            ResourceId(id): ResourceId,
            AccountId(account): AccountId,
            JsonBody(input): JsonBody<MemberRoleRequest>,
        ) -> Result<StatusCode, HttpError> {
            set_role(&state, caller, $target(id), account, input).await
        }

        /// Removes someone, or takes the caller out.
        #[utoipa::path(
            delete, path = $item, tag = "sharing", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid"), ("accountId" = String, Path, format = "uuid")),
            responses(
                (status = 204, description = "Removed"),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 403, description = "A member may only remove themselves", body = ErrorResponse),
                (status = 404, description = "No such goal, project or member", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse),
                (status = 422, description = "The owner cannot leave (OWNER_STAYS)", body = ErrorResponse)
            )
        )]
        async fn $remove(
            State(state): State<Planning>,
            caller: Caller,
            ResourceId(id): ResourceId,
            AccountId(account): AccountId,
        ) -> Result<StatusCode, HttpError> {
            remove(&state, caller, $target(id), account).await
        }
    };
}

member_routes!(
    Shared::Goal,
    "goalId",
    "/api/v1/goals/{goalId}/members",
    "/api/v1/goals/{goalId}/members/{accountId}",
    list_goal,
    invite_goal,
    set_goal,
    remove_goal
);

member_routes!(
    Shared::Project,
    "projectId",
    "/api/v1/projects/{projectId}/members",
    "/api/v1/projects/{projectId}/members/{accountId}",
    list_project,
    invite_project,
    set_project,
    remove_project
);

/// The caller's open invitations.
#[utoipa::path(
    get, path = "/api/v1/invitations", tag = "sharing",
    operation_id = "listInvitations",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Oldest first", body = ListResponse<InvitationDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn invitations(
    State(state): State<Planning>,
    caller: Caller,
    saved: Option<Extension<SavedNames>>,
) -> Result<Json<ListResponse<InvitationDto>>, HttpError> {
    let open = state.sharing.invitations(caller.user_id).await?;
    let names = state
        .people
        .known(open.iter().map(|invitation| invitation.owner))
        .await?;
    let items = open
        .into_iter()
        .map(|invitation| InvitationDto {
            id: invitation.id.to_string(),
            kind: match invitation.target {
                Shared::Goal(_) => SharedKindDto::Goal,
                Shared::Project(_) => SharedKindDto::Project,
            },
            title: invitation.title,
            owner: names
                .get(&invitation.owner)
                .map_or(UNKNOWN, |person| person.name.as_str())
                .to_owned(),
            owner_username: names
                .get(&invitation.owner)
                .map(|person| person.username.clone()),
            saved_name: saved
                .as_ref()
                .and_then(|names| names.get(&(invitation.target, invitation.owner)))
                .cloned(),
            role: role_dto(invitation.role),
        })
        .collect();
    Ok(response(items))
}

/// Joins a goal or project.
#[utoipa::path(
    post, path = "/api/v1/invitations/{invitationId}/accept", tag = "sharing",
    operation_id = "acceptInvitation",
    security(("bearerAuth" = [])),
    params(("invitationId" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Joined"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "No such open invitation", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn accept(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<StatusCode, HttpError> {
    state.sharing.accept(caller.user_id, id).await?;
    tracing::info!(user_id = %caller.user_id, invitation = %id, "api.sharing.accepted");
    Ok(StatusCode::NO_CONTENT)
}

/// Declines an open invitation.
#[utoipa::path(
    delete, path = "/api/v1/invitations/{invitationId}", tag = "sharing",
    operation_id = "declineInvitation",
    security(("bearerAuth" = [])),
    params(("invitationId" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Declined"),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "No such open invitation", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn decline(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<StatusCode, HttpError> {
    state.sharing.decline(caller.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn append_shared<T, D>(
    result: DomainResult<T>,
    membership: UnavailableShareDto,
    visible: &mut Vec<D>,
    unavailable: &mut Vec<UnavailableShareDto>,
    dto: impl FnOnce(T, String, RoleDto) -> D,
) -> DomainResult<()> {
    match result {
        Ok(record) => visible.push(dto(record, membership.owner, membership.role)),
        // A deletion fell between reading memberships and reading the record.
        Err(DomainError::EntityNotFound { .. }) => {}
        Err(error) if error.is_unreadable_record() => unavailable.push(membership),
        Err(error) => return Err(error),
    }
    Ok(())
}

/// The goals and projects of other people that the caller is in.
#[utoipa::path(
    get, path = "/api/v1/shared", tag = "sharing",
    operation_id = "listShared",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Goals, and projects shared directly or through a goal", body = DetailsResponse<SharedDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn shared(
    State(state): State<Planning>,
    caller: Caller,
) -> Result<Json<DetailsResponse<SharedDto>>, HttpError> {
    let items = state.sharing.shared(caller.user_id).await?;
    let names = state
        .people
        .names(items.iter().map(|item| item.owner))
        .await?;
    let mut data = SharedDto {
        goals: Vec::new(),
        projects: Vec::new(),
        unavailable: Vec::new(),
    };
    for item in items {
        let owner = names
            .get(&item.owner)
            .map_or(UNKNOWN, String::as_str)
            .to_owned();
        let membership = UnavailableShareDto {
            id: item.target.id().to_string(),
            kind: match item.target {
                Shared::Goal(_) => SharedKindDto::Goal,
                Shared::Project(_) => SharedKindDto::Project,
            },
            owner,
            role: role_dto(item.role),
        };
        match item.target {
            Shared::Goal(id) => append_shared(
                state.goals.get(item.owner, id).await,
                membership,
                &mut data.goals,
                &mut data.unavailable,
                |goal, owner, role| SharedGoalDto {
                    goal: goals::dto(&goal),
                    owner,
                    role,
                },
            )?,
            Shared::Project(id) => append_shared(
                state.projects.get(item.owner, id).await,
                membership,
                &mut data.projects,
                &mut data.unavailable,
                |project, owner, role| SharedProjectDto {
                    project: projects::dto(&project),
                    owner,
                    role,
                },
            )?,
        }
    }
    Ok(Json(DetailsResponse { data }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_unreadable_record_preserves_its_membership_and_other_rows() -> DomainResult<()> {
        let [unreadable, healthy, deleted, offline] =
            [1, 2, 3, 4].map(|_| milestones_core::clock::identifier());
        let membership = |id: Uuid| UnavailableShareDto {
            id: id.to_string(),
            kind: SharedKindDto::Project,
            owner: "Robin".to_owned(),
            role: RoleDto::Viewer,
        };
        let mut visible = Vec::new();
        let mut unavailable = Vec::new();
        let mut append = |result, id| {
            append_shared(
                result,
                membership(id),
                &mut visible,
                &mut unavailable,
                |record, owner, role| (record, owner, role),
            )
        };
        append(
            Err(DomainError::unreadable_record(
                "database.projects.row.invalid",
                "read failed",
            )),
            unreadable,
        )?;
        append(Ok("Garden"), healthy)?;
        append(
            Err(DomainError::not_found("Project", deleted.to_string())),
            deleted,
        )?;
        let failed = append(
            Err(DomainError::internal(
                "database.projects.get.failed",
                "pool unavailable",
            )),
            offline,
        );
        assert!(failed.is_err());
        assert_eq!(visible, [("Garden", "Robin".to_owned(), RoleDto::Viewer)]);
        assert_eq!(unavailable, [membership(unreadable)]);
        Ok(())
    }
}
