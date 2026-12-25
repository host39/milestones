//! Who is in a shared goal or project, as the server told this device. Changing it takes keys and
//! the server, which is what `milestones-client` does: these repositories only answer.

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Invitation, Member, NewMember, Record, Role, ShareRepository,
    Shared, SharedItem,
};
use uuid::Uuid;

use crate::spaces::Space;
use crate::store::{Data, Store};

fn unavailable<T>() -> DomainResult<T> {
    Err(DomainError::business_rule(
        "Unlock your data on a device that is online to change who is in it.",
        "SHARING_UNAVAILABLE",
    ))
}

impl Data {
    fn target_record(&self, target: Shared) -> Option<&Record> {
        match target {
            Shared::Goal(id) => self.goals.get(id).map(|row| row.record()),
            Shared::Project(id) => self.projects.get(id).map(|row| row.record()),
        }
        .filter(|record| !record.is_deleted())
    }

    pub fn space_of(&self, target: Shared) -> Option<&Space> {
        let mut spaces = self.spaces.iter();
        spaces.find(|space| space.target == Some(target))
    }

    /// The owner of a live goal or project, and what the account may do with it.
    pub fn access(&self, account: Uuid, target: Shared) -> Option<(Uuid, Role)> {
        let owner = self.target_record(target)?.owner();
        if owner == account {
            return Some((owner, Role::Owner));
        }
        let space = self.space_of(target)?;
        (space.account == account && space.owner == owner).then_some((owner, space.role))
    }

    pub fn role(&self, account: Uuid, target: Shared) -> Option<Role> {
        self.access(account, target).map(|(_, role)| role)
    }

    pub fn confirm_audience(&self, source: Uuid, destination: Shared) -> DomainResult<()> {
        let mut source_people: Vec<_> = self.people_in(Shared::Project(source)).iter().collect();
        if let Some(goal) = self
            .projects
            .get(source)
            .and_then(|row| row.header.goal_id())
        {
            source_people.extend(self.people_in(Shared::Goal(goal)));
        }
        let mut destination_people: Vec<_> = self.people_in(destination).iter().collect();
        if let Shared::Project(project) = destination
            && let Some(goal) = self
                .projects
                .get(project)
                .and_then(|row| row.header.goal_id())
        {
            destination_people.extend(self.people_in(Shared::Goal(goal)));
        }
        if destination_people.iter().any(|member| {
            !source_people
                .iter()
                .any(|known| known.account == member.account)
        }) {
            return Err(milestones_core::domains::sharing::sharing_confirmation_required());
        }
        Ok(())
    }

    pub fn people_in(&self, target: Shared) -> &[Member] {
        self.space_of(target).map_or(&[], |space| &space.members)
    }
}

#[async_trait]
impl ShareRepository for Store {
    async fn role(&self, account: Uuid, target: Shared) -> DomainResult<Option<(Uuid, Role)>> {
        Ok(self.read(|data| data.access(account, target)))
    }

    async fn project_of(&self, work: Uuid) -> DomainResult<Option<Uuid>> {
        Ok(self.read(|data| data.work.get(work).map(|row| row.parent.project_id())))
    }

    async fn shared(&self, account: Uuid) -> DomainResult<Vec<SharedItem>> {
        Ok(self.read(|data| {
            data.spaces
                .iter()
                .filter(|space| space.owner != account)
                .filter_map(|space| {
                    let target = space.target?;
                    let (owner, role) = data.access(account, target)?;
                    Some(SharedItem {
                        target,
                        owner,
                        role,
                    })
                })
                .collect()
        }))
    }

    async fn members(&self, _owner: Uuid, target: Shared) -> DomainResult<Vec<Member>> {
        Ok(self.read(|data| data.people_in(target).to_vec()))
    }

    async fn invite(
        &self,
        _owner: Uuid,
        _target: Shared,
        _member: &NewMember,
    ) -> DomainResult<bool> {
        unavailable()
    }

    async fn set_role(
        &self,
        _owner: Uuid,
        _target: Shared,
        _account: Uuid,
        _role: Role,
    ) -> DomainResult<bool> {
        unavailable()
    }

    async fn remove(&self, _owner: Uuid, _target: Shared, _account: Uuid) -> DomainResult<bool> {
        unavailable()
    }

    async fn invitations(&self, _account: Uuid) -> DomainResult<Vec<Invitation>> {
        Ok(self.read(|data| data.invitations.clone()))
    }

    async fn accept(&self, _account: Uuid, _invitation: Uuid) -> DomainResult<bool> {
        unavailable()
    }

    async fn decline(&self, _account: Uuid, _invitation: Uuid) -> DomainResult<bool> {
        unavailable()
    }
}
