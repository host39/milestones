//! Who can open what. The server decides who is in a goal or project and refuses everybody else.
//! The owner's device gives the key to those people, and makes a new one when somebody leaves.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::Timestamp;
use milestones_contracts::sealed::{
    EnvelopeDto, FindPersonRequest, IdDto, InviteToSpaceRequest, PersonDto, SaveSpaceRequest,
    SavedSpaceDto, SpaceDto, SpaceInvitationDto, SpaceTargetDto,
};
use milestones_contracts::{
    DetailsResponse, InviteMemberRequest, MemberRoleRequest, RoleDto, SharedKindDto,
};
use milestones_core::domains::sealed::{MAX_INVITATION_TITLE, SEALED_HISTORY_CHANGED};
use milestones_core::{DomainError, Role, Shared, SharingService};
use milestones_device::Store;
use milestones_device::rows::DirectGrant;
use rsauth::AuthError;
use rsauth::vault::{Familiarity, Group, Seat, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{ContactName, GROUPS, KeyCheck, Membership, seal};
use crate::problem::Problem;
use crate::random;
use crate::server::{Api, Call, Payload, Server};
use crate::state::State;
use crate::sync::{Held, INVITATION, SEALED, Upload, read_title, shared};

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

fn target_dto(target: Shared, goal: Option<Uuid>) -> SpaceTargetDto {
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

    /// Whether the owner let an account into a space. Only devices of the owner sign who has the
    /// key, so the group knows, and the server could name anybody.
    fn is_let_in(&self, store: &Store, held: &Held, account: Uuid) -> bool {
        if excluded(store, self.account, held.info.id, account) {
            return false;
        }
        let group = held.group.as_ref();
        group.is_some_and(|group| group.header().member(&account.to_string()).is_some())
            || self.invited.contains(&(held.info.id, account))
    }

    /// Whether the server names people whom this device did not see being let in, for the first
    /// time since the last synchronization.
    fn meets_strangers(&mut self, store: &Store) -> bool {
        let strangers: Vec<(Uuid, Uuid)> = self
            .owned()
            .flat_map(|held| {
                let direct = held.info.members.iter().filter(|member| !member.inherited);
                direct
                    .map(|member| member.person.id)
                    .filter(|account| {
                        !self.is_let_in(store, held, *account)
                            && store.direct_grant(self.account, held.info.id, *account)
                                != Some(DirectGrant::Removed)
                    })
                    .map(|account| (held.info.id, account))
            })
            .collect();
        let known = self.strangers.len();
        self.strangers.extend(strangers);
        self.strangers.len() > known
    }

    /// Before resending or moving any work, apply decisions from every owner device,
    /// even when the server still lists an old membership.
    pub(crate) async fn finish_removals<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        if self.require_grants().is_err() {
            return Ok(());
        }
        let owner = self.account;
        self.invited
            .retain(|(space, person)| !excluded(store, owner, *space, *person));
        let pending: Vec<_> = self
            .owned()
            .filter(|held| !self.ending.contains(&held.info.id))
            .filter_map(|held| {
                let id = held.info.id;
                held.group
                    .as_ref()?
                    .header()
                    .members
                    .iter()
                    .any(|member| {
                        member
                            .account
                            .parse()
                            .is_ok_and(|person| excluded(store, owner, id, person))
                    })
                    .then_some(id)
            })
            .collect();
        if !pending.is_empty() {
            self.note_unfinished();
            for id in pending {
                self.seat(api, store, id, true).await?;
            }
            self.circle.save(api, &self.ring).await?;
        }
        Ok(())
    }

    pub(crate) fn note_unfinished(&mut self) {
        if !self
            .waiting
            .iter()
            .any(|problem| problem.code == "UNFINISHED")
        {
            self.waiting.push(Problem::unfinished());
        }
    }

    /// Does what the owner of shared things has to do after any change: every shared goal and
    /// project has a key of its own, and exactly the people in it can open it. It can stop
    /// anywhere, and the next run continues.
    ///
    /// Answers whether the server has to be read again.
    pub async fn settle<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        if self.owned().next().is_none() {
            self.waiting.clear();
            return Ok(false);
        }
        if self.require_grants().is_err() {
            self.note_unfinished();
            return Ok(false);
        }
        let live: HashMap<Shared, Option<Uuid>> = store.owned(self.account).into_iter().collect();
        let invites = |held: &Held| held.info.members.iter().any(|member| !member.inherited);
        let goals: HashSet<Uuid> = self
            .owned()
            .filter(|held| invites(held) && !self.ending.contains(&held.info.id))
            .filter_map(|held| match held.info.target.map(shared)? {
                Shared::Goal(id) => live.contains_key(&Shared::Goal(id)).then_some(id),
                Shared::Project(_) => None,
            })
            .collect();
        let shared_goal = |goal: Option<Uuid>| goal.filter(|goal| goals.contains(goal));

        let mut missing: Vec<(Shared, Option<Uuid>)> = live
            .iter()
            .filter(|(target, goal)| {
                matches!(target, Shared::Project(_))
                    && shared_goal(**goal).is_some()
                    && self.space_of(self.account, **target).is_none()
            })
            .map(|(target, goal)| (*target, *goal))
            .collect();
        missing.sort_by_key(|(target, _)| target.id());

        let mut ended = Vec::new();
        let mut moved = Vec::new();
        for held in self.owned() {
            let Some(space) = held.info.target else {
                continue;
            };
            let target = shared(space);
            if self.ending.contains(&held.info.id) {
                ended.push(held.info.id);
                continue;
            }
            let Some(goal) = live.get(&target) else {
                ended.push(held.info.id);
                continue;
            };
            let goal = shared_goal(*goal);
            if !invites(held) && goal.is_none() {
                ended.push(held.info.id);
            } else if space.goal_id != goal {
                moved.push((held.info.id, target_dto(target, goal)));
            }
        }

        let mut changed = !(missing.is_empty() && moved.is_empty());
        for (id, target) in moved {
            let request = SaveSpaceRequest {
                account_history: self.account_history()?,
                target,
            };
            api.send("PUT", format!("{SEALED}/spaces/{id}"), &request)
                .await?;
        }
        for (target, goal) in missing {
            self.create_space(api, target, goal).await?;
        }
        self.ending.extend(ended.iter().copied());
        if changed || !ended.is_empty() {
            self.show_spaces(store);
        }
        // Nobody else gets a key before everything is where it belongs.
        self.push(api, store, Upload::Action).await?;
        for id in ended {
            // A move leaves unreadable records untouched. Keep their warning and the
            // owner's keys, without retrying a deletion the server cannot accept.
            if self.spaces.get(&id).is_some_and(Held::has_live_records) {
                continue;
            }
            api.act(
                "DELETE",
                self.observed_path(&format!("{SEALED}/spaces/{id}"))?,
            )
            .await?;
            changed = true;
            let held = self.spaces.remove(&id);
            self.ending.remove(&id);
            self.circle.trust.forget(&id.to_string());
            // These are spaces we own. Ending a share moves its current records,
            // but cannot acknowledge an earlier history on this device.
            if !held.is_some_and(|held| held.has_preserved_copy()) {
                api.0.drop_kept(id).await;
            }
        }
        if changed {
            self.circle.save(api, &self.ring).await?;
            return Ok(true);
        }

        self.waiting.clear();
        let owned: Vec<Uuid> = self.owned().map(|held| held.info.id).collect();
        if self.meets_strangers(store) {
            // Another device of the owner may have let them in.
            self.stale = true;
            return Ok(true);
        }
        for id in owned {
            self.seat(api, store, id, false).await?;
        }
        self.circle.save(api, &self.ring).await?;
        for (project, count) in store.unassign_departed(self.account, Timestamp::now())? {
            let target = target_dto(Shared::Project(project), None);
            self.waiting
                .push(Problem::assignments(target, title(store, target)?, count));
        }
        self.push(api, store, Upload::Action).await?;
        Ok(false)
    }

    /// Makes the key of a goal or project. Its records move with the next push.
    async fn create_space<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        target: Shared,
        goal: Option<Uuid>,
    ) -> Result<Uuid, Fault> {
        let id = Uuid::now_v7();
        let me = self.own_seat();
        let mut trust = self.circle.trust.clone();
        let (group, change) = self.circle.identity.create_group(
            &mut random,
            &self.ring.current,
            &mut trust,
            &id.to_string(),
            &[me],
        )?;
        api.send("POST", GROUPS, &change).await?;
        let target = target_dto(target, goal);
        let request = SaveSpaceRequest {
            account_history: self.account_history()?,
            target,
        };
        let reply = api
            .send("PUT", format!("{SEALED}/spaces/{id}"), &request)
            .await?;
        let DetailsResponse {
            data: SavedSpaceDto { history },
        } = serde_json::from_slice(&reply.body)?;
        if history.is_nil() {
            return Err(Fault::Answer("missing shared space history".to_owned()));
        }
        self.circle.trust = trust;
        let info = SpaceDto {
            id,
            owner: PersonDto {
                id: self.account,
                name: self.name.clone(),
                username: Some(self.username.clone()),
            },
            target: Some(target),
            role: RoleDto::Owner,
            history,
            previous_history: None,
            restore_seq: 0,
            seq: 0,
            members: Vec::new(),
        };
        self.spaces.insert(id, Held::new(info, Some(group)));
        Ok(id)
    }

    fn own_seat(&self) -> Seat {
        Seat {
            account: self.account.to_string(),
            key: self.circle.identity.public(),
            manager: true,
        }
    }

    /// The people who should have the key of a space. Whoever is invited has it already, so that
    /// the invitation can say what it is about; the server gives them nothing else.
    async fn seats<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        id: Uuid,
    ) -> Result<Option<Vec<Seat>>, Fault> {
        self.require_grants()?;
        let mut seats = vec![self.own_seat()];
        if self.ending.contains(&id) {
            return Ok(Some(seats));
        }
        let Some((target, people, unfinished)) = self.spaces.get(&id).and_then(|held| {
            let target = held.info.target?;
            let goal = target
                .goal_id
                .and_then(|goal| self.space_of(self.account, Shared::Goal(goal)));
            let mut people: BTreeMap<Uuid, (PersonDto, bool)> = BTreeMap::new();
            let mut unfinished = false;
            // A direct project invitation and access through its goal are independent.
            for source in [Some(held), goal].into_iter().flatten() {
                for member in source
                    .info
                    .members
                    .iter()
                    .filter(|member| !member.inherited)
                {
                    let account = member.person.id;
                    if store.direct_grant(self.account, source.info.id, account)
                        == Some(DirectGrant::Removed)
                    {
                        unfinished = true;
                        continue;
                    }
                    let allowed = self.is_let_in(store, source, account);
                    if !allowed && source.info.id != id {
                        // Only the goal's own prompt can approve a goal invitation.
                        continue;
                    }
                    let entry = people
                        .entry(account)
                        .or_insert_with(|| (member.person.clone(), false));
                    entry.1 |= allowed;
                }
            }
            Some((target, people, unfinished))
        }) else {
            return Ok(Some(seats));
        };
        if unfinished {
            self.note_unfinished();
        }
        for (account, (person, is_let_in)) in people {
            if self.left.contains(&(id, account)) {
                self.waiting
                    .push(Problem::person("MEMBER_LEFT", target, &person));
                continue;
            }
            if !is_let_in {
                self.waiting.push(Problem {
                    title: title(store, target)?,
                    ..Problem::person("MEMBER_NEW", target, &person)
                });
                continue;
            }
            if let Entry::Vacant(slot) = self.keys.entry(account) {
                match self.circle.check(api, account).await {
                    Ok(Some((key, _))) => {
                        slot.insert(key);
                    }
                    Ok(None) => {}
                    // This lookup says nothing about the member's key. Keep every seat and
                    // postpone fresh writes in just this space until the lookup succeeds.
                    Err(fault) if fault.is_temporary_read() => {
                        if let Some(held) = self.spaces.get_mut(&id) {
                            held.sharing_pending = true;
                        }
                        self.waiting.push(Problem {
                            title: title(store, target)?,
                            ..Problem::person("CONTACT_UNAVAILABLE", target, &person)
                        });
                        return Ok(None);
                    }
                    // This person's public key is malformed. Leave this group's seats untouched.
                    // In particular, never report that a pending key replacement succeeded.
                    Err(Fault::Vault(VaultError::Invalid(_))) => {
                        self.waiting.push(Problem {
                            title: title(store, target)?,
                            ..Problem::person("UNFINISHED", target, &person)
                        });
                        return Ok(None);
                    }
                    Err(fault) => return Err(fault),
                }
            }
            let name = account.to_string();
            let problem = match self.keys.get(&account) {
                None => "KEY_MISSING",
                Some(key) => match self.circle.trust.familiarity(&name, key)? {
                    Familiarity::New => "KEY_NEW",
                    Familiarity::Changed => "KEY_CHANGED",
                    _ => {
                        seats.push(Seat {
                            account: name,
                            key: key.clone(),
                            manager: false,
                        });
                        continue;
                    }
                },
            };
            self.waiting.push(Problem::person(problem, target, &person));
        }
        Ok(Some(seats))
    }

    /// Gives the key to exactly the people in a space.
    async fn seat<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        id: Uuid,
        removals_only: bool,
    ) -> Result<(), Fault> {
        // A deferred contact check must never let a departing member read fresh work.
        if removals_only && let Some(held) = self.spaces.get_mut(&id) {
            held.sharing_pending = true;
        }
        let Some(mut seats) = self.seats(api, store, id).await? else {
            return Ok(());
        };
        // Somebody who left and came back is taken out first, and gets the new key.
        for _ in 0..2 {
            let Some(group) = self.spaces.get(&id).and_then(|held| held.group.as_ref()) else {
                return Ok(());
            };
            if removals_only {
                seats.retain(|seat| group.header().member(&seat.account).is_some());
            }
            let departed: Vec<String> = group.departed().into_iter().map(str::to_owned).collect();
            let next: Vec<Seat> = seats
                .iter()
                .filter(|seat| !departed.contains(&seat.account))
                .cloned()
                .collect();
            if !differs(group, &next)? {
                break;
            }
            let whole = next.len() == seats.len();
            match self.change_group(api, id, &next).await {
                Err(fault) if has_left(&fault) => {
                    self.add_each(api, id, next).await?;
                    break;
                }
                result => result?,
            }
            if whole {
                break;
            }
            seats.sort_by(|a, b| a.account.cmp(&b.account));
        }
        if let Some(held) = self.spaces.get_mut(&id) {
            held.sharing_pending = false;
        }
        Ok(())
    }

    async fn change_group<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        id: Uuid,
        seats: &[Seat],
    ) -> Result<(), Fault> {
        let Some(group) = self.spaces.get(&id).and_then(|held| held.group.as_ref()) else {
            return Ok(());
        };
        let mut trust = self.circle.trust.clone();
        let (changed, change) = group.change(
            &mut random,
            &self.circle.identity,
            &self.ring.current,
            &mut trust,
            seats,
            false,
        )?;
        if let Err(fault) = api.send("PUT", format!("{GROUPS}/{id}"), &change).await {
            // A failed response can follow a committed change. Keep the last confirmed
            // trust and refresh the group's seats before preparing another request.
            self.stale = true;
            if !has_left(&fault) {
                self.note_unfinished();
            }
            return Err(fault);
        }
        self.circle.trust = trust;
        if let Some(held) = self.spaces.get_mut(&id) {
            held.group = Some(changed);
        }
        Ok(())
    }

    /// Somebody who left has to ask for their seat before they can have it again, and the server
    /// does not say who. Everybody else gets theirs.
    async fn add_each<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        id: Uuid,
        seats: Vec<Seat>,
    ) -> Result<(), Fault> {
        let Some(group) = self.spaces.get(&id).and_then(|held| held.group.as_ref()) else {
            return Ok(());
        };
        let (mut seats, added): (Vec<Seat>, Vec<Seat>) = seats
            .into_iter()
            .partition(|seat| group.header().member(&seat.account).is_some());
        if differs(group, &seats)? {
            self.change_group(api, id, &seats).await?;
        }
        for seat in added {
            let account = seat.account.clone();
            seats.push(seat);
            match self.change_group(api, id, &seats).await {
                Err(fault) if has_left(&fault) => {
                    seats.pop();
                    self.note_left(id, &account);
                }
                result => result?,
            }
        }
        Ok(())
    }

    fn note_left(&mut self, id: Uuid, account: &str) {
        let Some(info) = self.spaces.get(&id).map(|held| &held.info) else {
            return;
        };
        let member = info
            .members
            .iter()
            .find(|member| member.person.id.to_string() == account);
        if let Some((target, member)) = info.target.zip(member) {
            self.waiting
                .push(Problem::person("MEMBER_LEFT", target, &member.person));
            self.left.insert((id, member.person.id));
        }
    }

    /// Takes the seats in the groups of `spaces`, which the person joined in Milestones. Without
    /// one, the person left the group before, or its owner has yet to add them.
    pub(crate) async fn take_seats<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        spaces: &[SpaceDto],
    ) -> Result<(), Fault> {
        let joined: Vec<Uuid> = spaces
            .iter()
            .filter(|space| {
                let held = self.spaces.get(&space.id);
                space.owner.id != self.account
                    && (self.stale || held.is_none_or(|held| held.group.is_none()))
            })
            .map(|space| space.id)
            .collect();
        if joined.is_empty() {
            return Ok(());
        }
        let groups: Vec<Membership> = api.list(GROUPS.to_owned()).await?;
        for id in joined {
            let answer = match groups.iter().find(|group| group.id == id) {
                Some(group) if group.accepted => continue,
                Some(_) => "accept",
                None => "rejoin",
            };
            match api.act("POST", format!("{GROUPS}/{id}/{answer}")).await {
                Err(fault) if !fault.is_missing() => return Err(fault),
                _ => {}
            }
        }
        Ok(())
    }

    /// The owners whose sharing key is not the one that the person accepted. They replaced it, or
    /// somebody took their place.
    pub(crate) fn changed_owners(&self) -> impl Iterator<Item = Problem> {
        self.spaces.values().filter_map(|held| {
            let owner = &held.info.owner;
            let changed = self.circle.trust.changed(held.group.as_ref()?.header());
            let is_changed =
                owner.id != self.account && changed.contains(&owner.id.to_string().as_str());
            is_changed
                .then_some(held.info.target?)
                .map(|target| Problem::person("KEY_CHANGED", target, owner))
        })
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
                "This person has not turned on encryption, so they could not open it.",
                "MEMBER_NOT_ENCRYPTED",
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
        if !check.is_accepted() || confirmed != Some(&expected) {
            return Err(Fault::Key(check));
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
                let id = self.create_space(api, target, goal).await?;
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

fn has_left(fault: &Fault) -> bool {
    #[derive(serde::Deserialize)]
    struct Refusal {
        error: String,
    }
    matches!(fault, Fault::Refused(reply) if serde_json::from_slice::<Refusal>(&reply.body)
        .is_ok_and(|refusal| refusal.error == AuthError::LEFT_GROUP))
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

/// Whether the group has other people or keys than `seats`.
fn differs(group: &Group, seats: &[Seat]) -> Result<bool, Fault> {
    let members = &group.header().members;
    if members.len() != seats.len() || !group.departed().is_empty() {
        return Ok(true);
    }
    for seat in seats {
        let fingerprint = seat.key.fingerprint(&seat.account)?;
        if group
            .header()
            .member(&seat.account)
            .is_none_or(|member| member.fingerprint != fingerprint)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
