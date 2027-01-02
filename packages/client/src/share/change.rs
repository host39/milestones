//! A single proposed change to the signed group and its Milestones rows.

use std::collections::{BTreeMap, BTreeSet};

use milestones_contracts::SharedKindDto;
use milestones_contracts::sealed::{
    NewMemberDto, PlacedSpaceDto, SavedGroupsDto, SharingChangeDto, SpacePersonDto,
    SpacePositionDto,
};
use milestones_core::{Shared, clock};
use milestones_device::Store;
use rsauth::vault::{Access, Changed, Operation, Plan, Planned, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::people;
use crate::random;
use crate::server::{Api, Server};
use crate::share::target_dto;
use crate::state::State;

#[derive(Default)]
pub(crate) struct Rows {
    pub spaces: Vec<PlacedSpaceDto>,
    pub ended: Vec<SpacePositionDto>,
    pub invited: Vec<NewMemberDto>,
    pub removed: Vec<SpacePersonDto>,
}

pub(crate) struct Publication {
    pub rows: SharingChangeDto,
    pub plan: Option<Box<Plan>>,
}

impl State {
    async fn plan<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        operations: &[Operation],
    ) -> Result<Option<Box<Plan>>, Fault> {
        if operations.is_empty() {
            return Ok(None);
        }
        loop {
            let revision = self.circle.vault_state().revision;
            let planned = self.groups.plan(
                &mut random,
                self.caller(),
                (&self.circle.trust, revision),
                operations,
                &self.people,
            );
            match planned {
                Ok(Planned::Nothing) => return Ok(None),
                Ok(Planned::Ready(plan)) => return Ok(Some(plan)),
                Ok(Planned::People(accounts)) => {
                    self.people.extend(people(api, &accounts).await?);
                }
                Err(error @ (VaultError::Untrusted(_) | VaultError::KeyChanged(_))) => {
                    let account = match &error {
                        VaultError::Untrusted(account) | VaultError::KeyChanged(account) => account,
                        _ => unreachable!(),
                    };
                    let added = operations.iter().any(|operation| matches!(operation, Operation::Share { people, .. } | Operation::Add { people, .. } if people.contains(account)));
                    if added
                        || self
                            .people
                            .insert(account.clone(), None)
                            .flatten()
                            .is_none()
                    {
                        return Err(error.into());
                    }
                }
                Err(error) => return Err(error.into()),
                Ok(_) => return Err(Fault::Answer("Unknown sharing plan".to_owned())),
            }
        }
    }

    pub(crate) async fn publication<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        operations: &[Operation],
        rows: Rows,
    ) -> Result<Option<Publication>, Fault> {
        let plan = self.plan(api, operations).await?;
        if plan.is_none()
            && rows.spaces.is_empty()
            && rows.invited.is_empty()
            && rows.removed.is_empty()
            && rows.ended.is_empty()
        {
            return Ok(None);
        }
        let groups = plan
            .as_ref()
            .map(|plan| serde_json::to_value(plan.request()))
            .transpose()?;
        Ok(Some(Publication {
            plan,
            rows: SharingChangeDto {
                account_history: self.account_history()?,
                groups,
                spaces: rows.spaces,
                ended: rows.ended,
                invited: rows.invited,
                removed: rows.removed,
            },
        }))
    }

    pub(crate) async fn replacement_publication<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<Option<Publication>, Fault> {
        let retained: BTreeMap<_, _> = store
            .owned(self.account)
            .into_iter()
            .filter(|(target, _)| self.space_of(self.account, *target).is_some())
            .map(|(target, parent)| (target.id(), (target, parent)))
            .collect();
        let signed: BTreeSet<_> = self
            .owned()
            .filter(|held| {
                self.verified_group(held.info.id, self.account)
                    .is_some_and(|group| group.header().is_some())
            })
            .map(|held| held.info.id)
            .collect();
        let mut rows = Rows::default();
        let mut projects = Vec::new();
        let mut goals = Vec::new();
        let mut placements = Vec::new();
        for held in self.owned() {
            let id = held.info.id;
            let group = id.to_string();
            let is_goal = held
                .info
                .target
                .is_some_and(|target| target.kind == SharedKindDto::Goal);
            let Some(&(target, parent)) = retained.get(&id) else {
                let operations = if is_goal { &mut goals } else { &mut projects };
                operations.push(Operation::Delete { group });
                continue;
            };
            let old = self
                .verified_group(id, self.account)
                .ok_or_else(Self::sharing_unavailable)?;
            let parent = parent.filter(|parent| {
                retained
                    .get(parent)
                    .is_some_and(|(target, _)| matches!(target, Shared::Goal(_)))
                    && (old.header().is_none() || signed.contains(parent))
            });
            let next = parent.map(|id| id.to_string());
            if old.header().is_some() {
                let operations = if is_goal { &mut goals } else { &mut projects };
                if old.parent().is_some() {
                    operations.push(Operation::Move {
                        group: group.clone(),
                        parent: None,
                    });
                }
                operations.push(Operation::Stop {
                    group: group.clone(),
                });
                operations.push(Operation::Renew {
                    group: group.clone(),
                });
                if next.is_some() {
                    placements.push(Operation::Move {
                        group,
                        parent: next,
                    });
                }
            } else if old.parent() != next.as_deref() {
                projects.push(Operation::Move {
                    group,
                    parent: None,
                });
                if next.is_some() {
                    placements.push(Operation::Move {
                        group: id.to_string(),
                        parent: next,
                    });
                }
            }
            rows.spaces.push(PlacedSpaceDto {
                target: target_dto(target, parent),
                history: clock::identifier(),
            });
        }
        projects.extend(goals);
        projects.extend(placements);
        self.publication(api, &projects, rows).await
    }

    pub(crate) fn accept_group_receipt(
        &mut self,
        plan: Plan,
        receipt: Option<SavedGroupsDto>,
        rows: Option<&SharingChangeDto>,
    ) -> Result<(), Fault> {
        let receipt = receipt.ok_or_else(|| Fault::Answer("missing group receipt".to_owned()))?;
        if self.access() == Access::EndToEnd
            && receipt.revision != self.circle.vault_state().revision.checked_add(1)
        {
            return Err(Fault::Answer("invalid sharing revision".to_owned()));
        }
        let changed = Changed {
            history: receipt.history,
            position: receipt.position,
            revision: receipt.revision,
        };
        if let Some(rows) = rows {
            self.defer_changed(&plan, rows);
        }
        self.groups.done(&mut self.circle.trust, plan, &changed);
        if let Some(revision) = changed.revision {
            self.circle.committed(revision);
        }
        Ok(())
    }

    pub(super) async fn change<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        operations: &[Operation],
        rows: Rows,
    ) -> Result<bool, Fault> {
        let Some(publication) = self.publication(api, operations, rows).await? else {
            return Ok(false);
        };
        self.send_sharing(api, publication).await?;
        Ok(true)
    }

    /// Remember a previously admitted member excluded during another person's
    /// removal. The reviewed key can be granted again without a second invitation.
    fn defer_changed(&mut self, plan: &Plan, rows: &SharingChangeDto) {
        for edit in &plan.request().groups {
            let Ok(space) = edit.id.parse::<Uuid>() else {
                continue;
            };
            if rows.ended.iter().any(|ended| ended.id == space) {
                continue;
            }
            let Some(group) = self.groups.group(&edit.id) else {
                continue;
            };
            for person in group.members() {
                let Ok(account) = person.account.parse::<Uuid>() else {
                    continue;
                };
                if person.accepted
                    && self
                        .people
                        .get(&person.account)
                        .is_some_and(Option::is_none)
                    && !rows
                        .removed
                        .iter()
                        .any(|row| row.space_id == space && row.account_id == account)
                {
                    self.invited.insert((space, account));
                }
            }
        }
    }

    pub(super) fn has_direct(&self, space: Uuid, account: Uuid) -> bool {
        let account = account.to_string();
        self.groups
            .group(&space.to_string())
            .and_then(|group| group.header())
            .is_some_and(|head| head.own_people().any(|person| person.account == account))
    }
}
