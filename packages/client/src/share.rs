//! Who can open what. The server decides who is in a goal or project and refuses everybody else.
//! The owner's device gives the key to those people, and makes a new one when somebody leaves.

use milestones_contracts::sealed::{
    EnvelopeDto, FindPersonRequest, IdDto, NewMemberDto, SpaceInvitationDto, SpacePersonDto,
    SpaceTargetDto,
};
use milestones_contracts::{
    DetailsResponse, InviteMemberRequest, MemberRoleRequest, RoleDto, SharedKindDto,
};
use milestones_core::domains::sealed::MAX_INVITATION_TITLE;
use milestones_core::{DomainError, Role, Shared, SharingService};
use milestones_device::Store;
use rsauth::vault::{Access, Keys, Operation, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{ContactName, KeyCheck, seal};
use crate::server::{Api, Call, Payload, Server};
use crate::state::State;
use crate::sync::{Held, INVITATION, SEALED, Upload, read_title, shared};

mod change;
mod places;
pub(crate) use change::Publication;
use change::Rows;
mod settle;
#[cfg(test)]
mod tests;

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
            .filter(|held| held.has_target() && held.info.owner.id == self.account)
    }

    fn space_of(&self, owner: Uuid, target: Shared) -> Option<&Held> {
        self.spaces
            .get(&target.id())
            .filter(|held| held.info.owner.id == owner)
            .filter(|held| held.info.target.map(shared) == Some(target))
    }

    /// Notes that the person wants an account in the shared goal or project `target`.
    pub async fn admit<S: Server>(
        &mut self,
        api: &Api<'_, S>,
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
        self.change(
            api,
            &[Operation::Add {
                group: space.to_string(),
                people: vec![account.to_string()],
            }],
            Rows::default(),
        )
        .await?;
        self.invited.remove(&(space, account));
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
        let verified_repeat =
            confirmed.is_none() && check.standing == "verified" && saved.as_deref() == Some(name);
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
            Access::EndToEnd
                if !check.is_accepted() || (!verified_repeat && confirmed != Some(&expected)) =>
            {
                return Err(Fault::Key(check));
            }
            Access::EndToEnd => {}
        }
        self.people.insert(account.to_string(), Some(key));
        if first {
            store.remember_contact(self.account, fingerprint, name.to_owned())?;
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
            self.people.insert(account.to_string(), Some(key));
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
            Action::Remove(target, account) => self.remove(api, sharing, *target, *account).await,
            Action::Accept(id, confirmed) => {
                // This device may not be the one that displayed the invitation.
                let owner = api
                    .list::<SpaceInvitationDto>(format!("{SEALED}/invitations"))
                    .await?
                    .into_iter()
                    .find(|offer| offer.space_id == *id)
                    .filter(|offer| offer.space_id == offer.target.id)
                    .map(|offer| offer.owner)
                    .ok_or_else(|| DomainError::not_found("Invitation", id.to_string()))?;
                let name = owner.username.as_deref().unwrap_or(&owner.name);
                self.confirm_contact(api, store, owner.id, name, confirmed.as_ref())
                    .await?;
                self.push(api, store, Upload::Action).await?;
                self.read_groups(api).await?;
                if self.shut.contains_key(id)
                    || (self.groups.group(&id.to_string()).is_some()
                        && self.verified_group(*id, owner.id).is_none())
                {
                    return Err(VaultError::Seal.into());
                }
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
                Ok(())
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
        if self.placements_pending(store)? {
            self.push(api, store, Upload::Action).await?;
            if self.placements_pending(store)? {
                return Err(Self::sharing_unavailable());
            }
        }
        self.confirm_contact(api, store, account, handle, confirmed)
            .await?;
        let space = target.id();
        let (operations, mut rows) = self.invite_plan(store, target, account)?;
        let invitation = NewMemberDto {
            space_id: space,
            account_id: account,
            role: input.role,
            invited_as: handle.to_owned(),
            title: None,
        };
        rows.invited.push(invitation.clone());
        let mut publication = self
            .publication(api, &operations, rows)
            .await?
            .ok_or(VaultError::Seal)?;
        let id = space.to_string();
        let group = publication
            .plan
            .as_ref()
            .and_then(|plan| plan.group(&id))
            .or_else(|| self.groups.group(&id))
            .ok_or(VaultError::Seal)?;
        publication.rows.invited[0].title = Self::invitation_title(store, group.keys(), target)?;
        match self
            .publish(api, store, Upload::Action, Some(publication))
            .await
        {
            Err(error) if error.code() == "LEFT_GROUP" => {
                let rows = Rows {
                    invited: vec![invitation],
                    ..Rows::default()
                };
                let retry = self.publication(api, &[], rows).await?;
                self.publish(api, store, Upload::Action, retry).await?;
                self.invited.insert((space, account));
            }
            result => {
                result?;
            }
        }
        Ok(())
    }

    fn invitation_title(
        store: &Store,
        keys: &Keys,
        target: Shared,
    ) -> Result<Option<EnvelopeDto>, Fault> {
        let Some(name) = title(store, target_dto(target, None))? else {
            return Ok(None);
        };
        if name.trim().is_empty() || name.chars().count() > 160 {
            return Ok(None);
        }
        let json = serde_json::to_string(&name)?;
        let title = seal(keys, target.id(), INVITATION, target.id(), 1, &json)?;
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
        if account == self.account {
            let path = self.member_path(access.owner, target, account)?;
            api.act("DELETE", path).await?;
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
            let operations = if self.has_direct(space, account) {
                vec![Operation::Remove {
                    group: space.to_string(),
                    people: vec![account.to_string()],
                }]
            } else {
                Vec::new()
            };
            let removed = vec![SpacePersonDto {
                space_id: space,
                account_id: account,
            }];
            self.change(
                api,
                &operations,
                Rows {
                    removed,
                    ..Rows::default()
                },
            )
            .await?;
            self.invited.remove(&(space, account));
        }
        Ok(())
    }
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
