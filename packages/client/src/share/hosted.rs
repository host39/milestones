//! Prepare a fresh project group without saving the owner's choice separately.

use milestones_contracts::RoleDto;
use milestones_contracts::sealed::SpaceDto;
use milestones_core::domains::sealed::{ProjectPublication, Space, SpaceScope};
use milestones_core::{Role, Shared, clock};
use milestones_device::Store;
use milestones_device::spaces::Move;
use milestones_planning::sharing::role;
use rsauth::vault::{Caller, Group, Seat};

use crate::fault::Fault;
use crate::random;
use crate::server::{Api, HostedProject, Server};
use crate::share::target_dto;
use crate::state::State;
use crate::sync::Held;

fn unavailable() -> Fault {
    Fault::rule(
        "Move this project in the Milestones app to update sharing.",
        "SHARING_UNAVAILABLE",
    )
}

fn observed(info: &SpaceDto, scope: SpaceScope) -> Space {
    Space {
        id: info.id,
        owner: info.owner.id,
        scope,
        role: role(info.role),
        history: info.history,
        previous_history: info.previous_history,
        restore_seq: info.restore_seq,
        seq: info.seq,
    }
}

impl State {
    pub(crate) async fn hosted_project<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<Option<HostedProject>, Fault> {
        let owner = self.account;
        let moves = store.pending_moves();
        let (project, previous, destination, confirmed) = match moves.as_slice() {
            [] => return Ok(None),
            [Move::Task { project, goal }] => {
                // A task move cannot authorize publishing the whole destination project.
                let inherited = goal.filter(|id| self.space_of(owner, Shared::Goal(*id)).is_some());
                let published = self
                    .space_of(owner, Shared::Project(*project))
                    .and_then(|held| held.info.target?.goal_id);
                return if published == inherited {
                    Ok(None)
                } else {
                    Err(unavailable())
                };
            }
            [
                Move::Project {
                    project,
                    previous,
                    destination,
                    confirmed,
                },
            ] => (*project, *previous, *destination, *confirmed),
            _ => return Err(unavailable()),
        };
        let target = Shared::Project(project);
        let goal = destination.and_then(|id| self.space_of(owner, Shared::Goal(id)));
        // A change to an existing group's seats could expose earlier records before
        // the move commits. Its direct invitations also belong to the old group.
        if previous.is_some_and(|id| self.space_of(owner, Shared::Goal(id)).is_some())
            || self.space_of(owner, target).is_some_and(|held| {
                goal.is_some() || held.info.target.is_some_and(|t| t.goal_id.is_some())
            })
        {
            return Err(unavailable());
        }
        let (Some(goal), Some(goal_id)) = (goal, destination) else {
            return Ok(None);
        };
        if !confirmed {
            return Err(milestones_core::domains::sharing::sharing_confirmation_required().into());
        }
        self.require_grants()?;
        self.require_recovered()?;
        let group = goal.group.as_ref().ok_or_else(unavailable)?;
        if self.has_unreadable()
            || !self.closed.is_empty()
            || goal.sharing_pending
            || goal.info.role != RoleDto::Owner
            || group.members().len() != goal.info.members.len() + 1
        {
            return Err(unavailable());
        }
        let mut seats = vec![self.own_seat()];
        let mut members = Vec::new();
        let mut keys = Vec::new();
        for member in &goal.info.members {
            let account = member.person.id;
            let name = account.to_string();
            if !member.joined
                || member.inherited
                || !group.members().contains(&name)
                || !self.is_let_in(store, goal, account)
            {
                return Err(unavailable());
            }
            let (key, _) = self
                .circle
                .check(api, account)
                .await?
                .ok_or_else(unavailable)?;
            if group
                .header()
                .member(&name)
                .ok_or_else(unavailable)?
                .fingerprint
                != key.fingerprint(&name)?
            {
                return Err(unavailable());
            }
            keys.push((account, key.clone()));
            members.push((account, role(member.role)));
            seats.push(Seat {
                account: name,
                key,
                manager: false,
            });
        }
        let epoch = group.header().epoch;
        let goal = observed(&goal.info, SpaceScope::Goal(goal_id));
        let private = &self.spaces.get(&owner).ok_or_else(unavailable)?.info;
        let account = observed(private, SpaceScope::Account);
        let id = clock::identifier();
        let (group, change) = Group::create(
            &mut random,
            Caller {
                identity: &self.circle.identity,
                keys: &self.ring.current,
                access: self.access(),
            },
            &mut self.circle.trust.clone(),
            &id.to_string(),
            &seats,
        )?;
        let info = SpaceDto {
            id,
            owner: private.owner.clone(),
            target: Some(target_dto(target, destination)),
            role: RoleDto::Owner,
            history: clock::identifier(),
            previous_history: None,
            restore_seq: 0,
            seq: 0,
            members: Vec::new(),
        };
        let project = observed(
            &info,
            SpaceScope::Project {
                id: project,
                goal: destination,
            },
        );
        let publication = ProjectPublication {
            account,
            goal,
            project,
            members,
            kid: group.keys().kid().to_string(),
        };
        // The Inbox receipt, private tombstones and projected records all pass through
        // the normal sealing and placement rules in the same action.
        store.begin_share(owner, id, target)?;
        self.spaces.insert(id, Held::new(info, Some(group)));
        self.show_spaces(store);
        Ok(Some(HostedProject {
            publication,
            epoch,
            keys,
            change,
        }))
    }
}
