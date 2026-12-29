//! Who can open what. The server decides who is in a goal or project and refuses everybody else.
//! The owner's device gives the key to those people, and makes a new one when somebody leaves.

use std::collections::HashSet;

use milestones_contracts::sealed::{
    EnvelopeDto, FindPersonRequest, IdDto, InviteToSpaceRequest, SpaceInvitationDto, SpaceTargetDto,
};
use milestones_contracts::{
    DetailsResponse, InviteMemberRequest, MemberRoleRequest, RoleDto, SharedKindDto,
};
use milestones_core::domains::sealed::{MAX_INVITATION_TITLE, SEALED_HISTORY_CHANGED};
use milestones_core::{DomainError, Role, Shared, SharingService};
use milestones_device::Store;
use milestones_device::rows::DirectGrant;
use rsauth::vault::Access;
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{ContactName, GROUPS, KeyCheck, seal};
use crate::server::{Api, Call, Payload, Server};
use crate::state::State;
use crate::sync::{Held, INVITATION, SEALED, Upload, read_title, shared};

mod hosted;
mod seats;
mod settle;

/// A change to who is in something.
pub(crate) enum Action {
    Invite(Shared, InviteMemberRequest, Option<serde_json::Value>),
    SetRole(Shared, Uuid, RoleDto),
    Remove(Shared, Uuid),
    Accept(Uuid, Option<serde_json::Value>),
    Decline(Uuid),
}

fn body<T: serde::de::DeserializeOwned>(call: &Call) -> Result<T, Fault> {
    let Payload::Json(body) = &call.payload else {
        return Err(DomainError::validation("Send a JSON body.").into());
    };
    serde_json::from_str(body)
        .map_err(|_| DomainError::validation("Check the fields and try again.").into())
}

impl Action {
    /// `None` for every other route.
    pub fn read(call: &Call) -> Result<Option<Self>, Fault> {
        let path = call.path.split('?').next().unwrap_or_default();
        let Some(path) = path.strip_prefix("/api/v1/") else {
            return Ok(None);
        };
        let parts: Vec<&str> = path.split('/').collect();
        let (Some(kind), Some(Ok(id))) = (parts.first(), parts.get(1).map(|id| id.parse())) else {
            return Ok(None);
        };
        // A device-local answer to a key prompt. Never forward this header to the server.
        let confirmed = || {
            call.headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("x-confirmed-contact"))
                .and_then(|(_, value)| serde_json::from_str(value).ok())
        };
        let target = match *kind {
            "goals" => Shared::Goal(id),
            "projects" => Shared::Project(id),
            "invitations" => {
                return Ok(match (call.method.as_str(), &parts[2..]) {
                    ("POST", ["accept"]) => Some(Self::Accept(id, confirmed())),
                    ("DELETE", []) => Some(Self::Decline(id)),
                    _ => None,
                });
            }
            _ => return Ok(None),
        };
        Ok(match (call.method.as_str(), &parts[2..]) {
            ("POST", ["members"]) => Some(Self::Invite(target, body(call)?, confirmed())),
            (method, ["members", account]) => {
                let Ok(account) = account.parse() else {
                    return Ok(None);
                };
                match method {
                    "PATCH" => {
                        let MemberRoleRequest { role } = body(call)?;
                        Some(Self::SetRole(target, account, role))
                    }
                    "DELETE" => Some(Self::Remove(target, account)),
                    _ => None,
                }
            }
            _ => None,
        })
    }
}

pub(crate) fn target_dto(target: Shared, goal: Option<Uuid>) -> SpaceTargetDto {
    match target {
        Shared::Goal(id) => SpaceTargetDto {
            kind: SharedKindDto::Goal,
            id,
            goal_id: None,
        },
        Shared::Project(id) => SpaceTargetDto {
            kind: SharedKindDto::Project,
            id,
            goal_id: goal,
        },
    }
}

impl State {
    fn owned(&self) -> impl Iterator<Item = &Held> {
        self.spaces
            .values()
            .filter(|held| held.is_shared() && held.info.owner.id == self.account)
    }

    fn space_of(&self, owner: Uuid, target: Shared) -> Option<&Held> {
        self.spaces
            .values()
            .filter(|held| held.info.owner.id == owner && !self.ending.contains(&held.info.id))
            .find(|held| held.info.target.map(shared) == Some(target))
    }

    /// Notes that the person wants an account in the shared goal or project `target`.
    pub async fn admit<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        target: Uuid,
        account: Uuid,
    ) -> Result<(), Fault> {
        let is_target = |held: &&Held| held.info.target.is_some_and(|space| space.id == target);
        let held = self.owned().find(is_target).filter(|held| {
            held.info
                .members
                .iter()
                .any(|member| member.person.id == account && !member.inherited)
        });
        let space = held.map(|held| held.info.id);
        let space = space.ok_or_else(|| DomainError::not_found("Member", account.to_string()))?;
        if store.direct_grant(self.account, space, account) == Some(DirectGrant::Removed) {
            return Err(Fault::rule(
                "Invite this person again to give them access.",
                "MEMBER_REMOVED",
            ));
        }
        self.save_grant(api, store, space, account, DirectGrant::Invited, &[])
            .await?;
        self.invited.insert((space, account));
        Ok(())
    }

    /// A previously accepted key alone cannot say who the person meant this time.
    async fn confirm_contact<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        account: Uuid,
        name: &str,
        confirmed: Option<&serde_json::Value>,
    ) -> Result<(), Fault> {
        let Some((key, mut check)) = self.circle.check(api, account).await? else {
            return Err(Fault::rule(
                "This person must sign in before they can open a shared space.",
                "MEMBER_KEY_UNAVAILABLE",
            ));
        };
        if self.inbox_unreadable() {
            return Err(Fault::rule(
                "Your saved contact names could not be opened.",
                "RECORDS_UNREADABLE",
            ));
        }
        let fingerprint = key.fingerprint(&account.to_string())?;
        let saved = store.contact_name(self.account, &fingerprint);
        let first = saved.is_none();
        check.contact = Some(Box::new(ContactName {
            name: name.to_owned(),
            saved,
        }));
        let expected = serde_json::json!([account, check.code, check.contact]);
        match self.access() {
            Access::Server => self
                .circle
                .trust
                .accept(&account.to_string(), &key, false)?,
            Access::OnlyMyDevices if !check.is_accepted() || confirmed != Some(&expected) => {
                return Err(Fault::Key(check));
            }
            Access::OnlyMyDevices => {}
        }
        self.keys.insert(account, key);
        if first {
            store.remember_contact(self.account, fingerprint, name.to_owned())?;
            self.push(api, store, Upload::Action).await?;
        }
        Ok(())
    }

    /// Takes the key of an account whose digits the person saw as `code`.
    pub async fn accept_key<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        account: Uuid,
        code: &str,
        verified: bool,
    ) -> Result<(), Fault> {
        for attempt in 1.. {
            let Some((key, check)) = self.circle.check(api, account).await? else {
                return Err(DomainError::not_found("Key", account.to_string()).into());
            };
            if check.code != code {
                return Err(Fault::Key(KeyCheck {
                    standing: "changed",
                    ..check
                }));
            }
            self.circle
                .trust
                .accept(&account.to_string(), &key, verified)?;
            self.keys.insert(account, key);
            match self.circle.save(api, &self.ring).await {
                Err(fault) if fault.is_behind() && attempt < 3 => {
                    self.stale = true;
                    self.refresh_keys(api).await?;
                }
                result => return result,
            }
        }
        Ok(())
    }

    /// Changes who is in something, or an invitation of this account. The caller then pulls.
    pub async fn act<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        sharing: &SharingService,
        action: &Action,
    ) -> Result<(), Fault> {
        match action {
            Action::Invite(target, input, confirmed) => {
                sharing.check_invite(self.account, *target).await?;
                self.invite(api, store, *target, input, confirmed.as_ref())
                    .await
            }
            Action::SetRole(target, account, role) => {
                sharing.access(self.account, *target, Role::Owner).await?;
                let path = self.member_path(self.account, *target, *account)?;
                let request = MemberRoleRequest { role: *role };
                api.send("PATCH", path, &request).await.map(drop)
            }
            Action::Remove(target, account) => {
                self.remove(api, store, sharing, *target, *account).await
            }
            Action::Accept(id, confirmed) => {
                // This device may not be the one that displayed the invitation.
                let owner = api
                    .list::<SpaceInvitationDto>(format!("{SEALED}/invitations"))
                    .await?
                    .into_iter()
                    .find(|offer| offer.space_id == *id)
                    .map(|offer| offer.owner)
                    .ok_or_else(|| DomainError::not_found("Invitation", id.to_string()))?;
                let name = owner.username.as_deref().unwrap_or(&owner.name);
                self.confirm_contact(api, store, owner.id, name, confirmed.as_ref())
                    .await?;
                api.act(
                    "POST",
                    self.observed_path(&format!("{SEALED}/spaces/{id}/invitation"))?,
                )
                .await
                .map(drop)
            }
            Action::Decline(id) => {
                api.act(
                    "DELETE",
                    self.observed_path(&format!("{SEALED}/spaces/{id}/invitation"))?,
                )
                .await?;
                self.leave(api, [*id]).await
            }
        }
    }

    fn member_path(&self, owner: Uuid, target: Shared, account: Uuid) -> Result<String, Fault> {
        let space = self
            .space_of(owner, target)
            .ok_or_else(|| DomainError::not_found("Member", account.to_string()))?;
        self.observed_path(&format!(
            "{SEALED}/spaces/{}/members/{account}",
            space.info.id
        ))
    }

    async fn invite<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        target: Shared,
        input: &InviteMemberRequest,
        confirmed: Option<&serde_json::Value>,
    ) -> Result<(), Fault> {
        self.require_grants()?;
        let handle = input.account.trim();
        let request = FindPersonRequest {
            account: handle.to_owned(),
        };
        let reply = api
            .send("POST", format!("{SEALED}/people"), &request)
            .await?;
        let DetailsResponse {
            data: IdDto { id: account },
        } = serde_json::from_slice(&reply.body)?;
        if account == self.account {
            return Err(DomainError::validation("This is your own account.")
                .with_field("account")
                .into());
        }
        self.confirm_contact(api, store, account, handle, confirmed)
            .await?;
        let space = match self.space_of(self.account, target) {
            Some(held) => held.info.id,
            None => {
                let goal = store
                    .owned(self.account)
                    .into_iter()
                    .find(|(owned, _)| *owned == target)
                    .and_then(|(_, goal)| goal)
                    .filter(|goal| self.space_of(self.account, Shared::Goal(*goal)).is_some());
                let id = self.create_space(api, store, target, goal).await?;
                self.show_spaces(store);
                self.push(api, store, Upload::Action).await?;
                self.circle.save(api, &self.ring).await?;
                id
            }
        };
        let title = self.invitation_title(store, space, target)?;
        let path = self.observed_path(&format!("{SEALED}/spaces/{space}/members"))?;
        let added = self.invited.insert((space, account));
        let request = InviteToSpaceRequest {
            account_id: account,
            role: input.role,
            invited_as: handle.to_owned(),
            title,
        };
        let result = api.send("POST", path, &request).await;
        // A lost response might mean the invitation succeeded. A history rejection
        // confirms it did not and must not authorize a key on the restored server.
        if added
            && result
                .as_ref()
                .is_err_and(|error| error.code() == SEALED_HISTORY_CHANGED)
        {
            self.invited.remove(&(space, account));
        }
        result?;
        self.save_grant(api, store, space, account, DirectGrant::Invited, &[])
            .await
    }

    fn invitation_title(
        &self,
        store: &Store,
        space: Uuid,
        target: Shared,
    ) -> Result<Option<EnvelopeDto>, Fault> {
        let Some(group) = self.spaces.get(&space).and_then(|held| held.group.as_ref()) else {
            return Ok(None);
        };
        let Some(name) = title(store, target_dto(target, None))? else {
            return Ok(None);
        };
        if name.trim().is_empty() || name.chars().count() > 160 {
            return Ok(None);
        }
        let json = serde_json::to_string(&name)?;
        let title = seal(group.keys(), space, INVITATION, target.id(), 1, &json)?;
        Ok(
            (title.sealed.len() <= MAX_INVITATION_TITLE).then_some(EnvelopeDto {
                kid: title.kid,
                sealed: title.sealed,
            }),
        )
    }

    async fn remove<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        sharing: &SharingService,
        target: Shared,
        account: Uuid,
    ) -> Result<(), Fault> {
        let access = sharing.access(self.account, target, Role::Viewer).await?;
        if account == access.owner {
            return Err(Fault::rule(
                "The owner cannot leave. Delete it, or remove the other people.",
                "OWNER_STAYS",
            ));
        }
        let path = if account == self.account {
            self.member_path(access.owner, target, account)?
        } else {
            if access.owner != self.account {
                return Err(DomainError::forbidden("Only the owner can do this.").into());
            }
            let space = self
                .space_of(access.owner, target)
                .filter(|held| {
                    held.info
                        .members
                        .iter()
                        .any(|member| !member.inherited && member.person.id == account)
                })
                .map(|held| held.info.id)
                .ok_or_else(|| DomainError::not_found("Member", account.to_string()))?;
            let path = self.observed_path(&format!("{SEALED}/spaces/{space}/members/{account}"))?;
            let projects = self.projects_of(store, target);
            self.save_grant(api, store, space, account, DirectGrant::Removed, &projects)
                .await?;
            self.invited.remove(&(space, account));
            self.note_unfinished();
            path
        };
        api.act("DELETE", path).await?;
        if account != self.account {
            return Ok(());
        }
        // The projects of a goal that this account was in only because of the goal.
        let left: Vec<Uuid> = self
            .spaces
            .values()
            .filter(|held| {
                let info = &held.info;
                if info.owner.id != access.owner {
                    return false;
                }
                let is_target = info.target.map(shared) == Some(target);
                let follows = match (target, info.target) {
                    (Shared::Goal(goal), Some(space)) => space.goal_id == Some(goal),
                    _ => false,
                };
                let direct = info
                    .members
                    .iter()
                    .any(|member| member.person.id == account && !member.inherited);
                is_target || (follows && !direct)
            })
            .map(|held| held.info.id)
            .collect();
        self.leave(api, left).await
    }

    fn projects_of(&self, store: &Store, target: Shared) -> Vec<Uuid> {
        let Shared::Goal(goal) = target else {
            return Vec::new();
        };
        let children: HashSet<_> = store
            .owned(self.account)
            .into_iter()
            .filter_map(|(project, parent)| (parent == Some(goal)).then_some(project))
            .collect();
        self.owned()
            .filter_map(|held| {
                let scope = held.info.target?;
                (scope.goal_id == Some(goal) || children.contains(&shared(scope)))
                    .then_some(held.info.id)
            })
            .collect()
    }

    /// Gives back keys. The owner's device then makes new ones.
    async fn leave<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        groups: impl IntoIterator<Item = Uuid>,
    ) -> Result<(), Fault> {
        for group in groups {
            match api.act("POST", format!("{GROUPS}/{group}/leave")).await {
                Ok(_) => {}
                // Never had the key, or the group is gone.
                Err(fault) if fault.is_missing() => {}
                Err(fault) => return Err(fault),
            }
            self.circle.trust.forget(&group.to_string());
        }
        Ok(())
    }
}

fn excluded(store: &Store, owner: Uuid, space: Uuid, person: Uuid) -> bool {
    matches!(
        store.direct_grant(owner, space, person),
        Some(DirectGrant::Removed | DirectGrant::Confirm)
    )
}

/// What the owner calls a goal or project of their own.
fn title(store: &Store, target: SpaceTargetDto) -> Result<Option<String>, Fault> {
    let kind = match target.kind {
        SharedKindDto::Goal => "goal",
        SharedKindDto::Project => "project",
    };
    let Some(row) = store.content(kind, target.id)? else {
        return Ok(None);
    };
    Ok(read_title(&row.bytes))
}
