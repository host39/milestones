//! Gives the key of a space to exactly the people in it.

use std::collections::BTreeMap;

use milestones_contracts::DetailsResponse;
use milestones_contracts::sealed::{PersonDto, SpaceDto, SpaceTargetDto};
use milestones_core::Shared;
use milestones_device::Store;
use milestones_device::rows::DirectGrant;
use rsauth::AuthError;
use rsauth::vault::{
    Access, Caller, Changed, Familiarity, Group, GroupPage, KeyRing, Operation, Planned, Seat,
    VaultError,
};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::GROUPS;
use crate::problem::Problem;
use crate::random;
use crate::server::{Api, Server};
use crate::share::title;
use crate::state::State;
use crate::vault::read_group_round;

/// Everybody in a space, and whether this account let them in.
type People = BTreeMap<Uuid, (PersonDto, bool)>;

impl State {
    pub(super) fn own_seat(&self) -> Seat {
        Seat {
            account: self.account.to_string(),
            key: self.circle.identity.public(),
            manager: true,
        }
    }

    /// The people the server names for a space, and whether this account let them in.
    fn people_of(&mut self, store: &Store, id: Uuid) -> Option<(SpaceTargetDto, People)> {
        let held = self.spaces.get(&id)?;
        let target = held.info.target?;
        let goal = target
            .goal_id
            .and_then(|goal| self.space_of(self.account, Shared::Goal(goal)));
        let mut people: People = BTreeMap::new();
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
        if unfinished {
            self.note_unfinished();
        }
        Some((target, people))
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
        let Some((target, people)) = self.people_of(store, id) else {
            return Ok(Some(seats));
        };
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
            if !self.keys.contains_key(&account)
                && !self
                    .find_member_key(api, store, id, target, &person)
                    .await?
            {
                return Ok(None);
            }
            let name = account.to_string();
            let problem = match self.keys.get(&account) {
                None => "KEY_MISSING",
                Some(key) if self.access() == Access::Server => {
                    seats.push(Seat {
                        account: name,
                        key: key.clone(),
                        manager: false,
                    });
                    continue;
                }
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

    /// Looks up the sharing key of a member. `false` when nothing can be said about it now, so the
    /// seats of this space have to stay as they are.
    async fn find_member_key<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        id: Uuid,
        target: SpaceTargetDto,
        person: &PersonDto,
    ) -> Result<bool, Fault> {
        let problem = match self.circle.check(api, person.id).await {
            Ok(found) => {
                if let Some((key, _)) = found {
                    self.keys.insert(person.id, key);
                }
                return Ok(true);
            }
            // This lookup says nothing about the member's key. Keep every seat and
            // postpone fresh writes in just this space until the lookup succeeds.
            Err(fault) if fault.is_temporary_read() => {
                if let Some(held) = self.spaces.get_mut(&id) {
                    held.sharing_pending = true;
                }
                "CONTACT_UNAVAILABLE"
            }
            // This person's public key is malformed. Leave this group's seats untouched.
            // In particular, never report that a pending key replacement succeeded.
            Err(Fault::Vault(VaultError::Invalid(_))) => "UNFINISHED",
            Err(fault) => return Err(fault),
        };
        self.waiting.push(Problem {
            title: title(store, target)?,
            ..Problem::person(problem, target, person)
        });
        Ok(false)
    }

    /// Gives the key to exactly the people in a space.
    pub(super) async fn seat<S: Server>(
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
            if !differs(group, &next)? && !group.needs_renewal(&self.circle.identity)? {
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
        // Server-open readers verify the latest header with the current manager key.
        if self.access() == Access::Server && group.needs_renewal(&self.circle.identity)? {
            return self.renew_server_group(api, id, seats).await;
        }
        let mut trust = self.circle.trust.clone();
        let (changed, change) = group.change(
            &mut random,
            Caller {
                identity: &self.circle.identity,
                keys: &self.ring.current,
                access: self.access(),
            },
            &mut trust,
            seats,
            group.needs_renewal(&self.circle.identity)?,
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

    async fn renew_server_group<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        id: Uuid,
        seats: &[Seat],
    ) -> Result<(), Fault> {
        let name = id.to_string();
        self.stale = true;
        let held = self
            .spaces
            .get(&id)
            .and_then(|held| held.group.as_ref())
            .ok_or(VaultError::Unproven)?;
        let caller = Caller {
            identity: &self.circle.identity,
            keys: &self.ring.current,
            access: self.access(),
        };
        let mut ring = self
            .ring
            .open_groups(self.account, self.sealed_groups.as_deref());
        let mut trust = self.circle.trust.clone();
        let revision = self.circle.vault_state().revision;
        let mut problems = read_group_round(api, caller, revision, &mut ring, &mut trust).await?;
        if let Some(fault) = problems.remove(&name) {
            return Err(fault);
        }
        let current = ring.group(&name).ok_or(VaultError::Unproven)?;
        let header = current.header().ok_or(VaultError::Unproven)?;
        if header != held.header()
            || header.parent.is_some()
            || current.members().len() != held.members().len()
            || !current
                .members()
                .iter()
                .all(|member| held.members().contains(&member.account))
        {
            return Err(Fault::rule(
                "Sharing changed. Try again.",
                "SHARING_CONFLICT",
            ));
        }
        let people: rsauth::vault::People = seats
            .iter()
            .map(|seat| (seat.account.clone(), Some(seat.key.clone())))
            .collect();
        let remove: Vec<_> = header
            .members
            .iter()
            .filter(|member| !people.contains_key(&member.account))
            .map(|member| member.account.clone())
            .collect();
        let add: Vec<_> = people
            .keys()
            .filter(|account| header.member(account).is_none())
            .cloned()
            .collect();
        let mut ops = Vec::new();
        if !remove.is_empty() {
            ops.push(Operation::Remove {
                group: name.clone(),
                people: remove,
            });
        }
        if !add.is_empty() {
            ops.push(Operation::Add {
                group: name.clone(),
                people: add,
            });
        }
        ops.push(Operation::Renew {
            group: name.clone(),
        });
        let Planned::Ready(plan) =
            ring.plan(&mut random, caller, (&trust, revision), &ops, &people)?
        else {
            return Err(VaultError::Unproven.into());
        };
        let request = plan.request();
        if request.groups.len() != 1
            || request.groups[0].id != name
            || !request.delete.is_empty()
            || request.trust.is_some()
        {
            return Err(VaultError::Seal.into());
        }
        let planned = plan
            .group(&name)
            .and_then(|group| group.header())
            .ok_or(VaultError::Unproven)?
            .clone();
        if planned.members.len() != seats.len()
            || seats.iter().any(|seat| {
                planned
                    .member(&seat.account)
                    .is_none_or(|member| member.manager != seat.manager)
            })
        {
            return Err(VaultError::Seal.into());
        }
        let answer = api
            .send("POST", "/api/auth/sharing/changes", request)
            .await?;
        let DetailsResponse { data: changed } =
            serde_json::from_slice::<DetailsResponse<Changed>>(&answer.body)?;
        let (group, verified_trust) = self
            .circle
            .checked_group(api, id, self.account, Access::Server)
            .await?;
        if group.header() != &planned
            || group.members().len() != seats.len()
            || !group
                .members()
                .iter()
                .all(|account| people.contains_key(account))
        {
            return Err(Fault::rule(
                "Sharing changed. Try again.",
                "SHARING_CONFLICT",
            ));
        }
        ring.done(&mut trust, *plan, &changed);
        self.sealed_groups =
            Some(ring.seal(&mut random, &self.ring.current, &self.account.to_string())?);
        self.circle.trust = verified_trust;
        self.spaces.get_mut(&id).expect("space is held").group = Some(group);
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
        // Invitations can be accepted before the owner's key is trusted. Read their
        // status without opening the groups or requesting their signature histories.
        let mut round = KeyRing::new().begin(Access::Server, &self.circle.trust);
        let mut memberships = BTreeMap::new();
        loop {
            let page: GroupPage = api.get(format!("{GROUPS}?{}", round.query())).await?;
            for id in &page.gone {
                memberships.remove(id);
            }
            for group in &page.groups {
                memberships.insert(group.id.clone(), group.accepted);
            }
            if !round.add(&self.ring.current, page)? {
                break;
            }
        }
        for id in joined {
            let answer = match memberships.get(&id.to_string()) {
                Some(true) => continue,
                Some(false) => "accept",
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
}

fn has_left(fault: &Fault) -> bool {
    matches!(fault, Fault::Refused(reply) if reply.code() == Some(AuthError::LeftGroup.code()))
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
