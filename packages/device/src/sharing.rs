//! An encrypted account opens its own goals and projects only: a record is readable with the key
//! of its account, which nobody else has.

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Invitation, Member, NewMember, Role, ShareRepository, Shared,
    SharedItem,
};
use uuid::Uuid;

use crate::store::{Data, Store};

fn unavailable<T>() -> DomainResult<T> {
    Err(DomainError::business_rule(
        "An encrypted account cannot share goals and projects yet.",
        "SHARING_UNAVAILABLE",
    ))
}

impl Data {
    /// What the account may do with a live goal or project.
    pub fn role(&self, account: Uuid, target: Shared) -> Option<Role> {
        let live = match target {
            Shared::Goal(id) => self.live_goal(account, id).is_some(),
            Shared::Project(id) => self.live_project(account, id).is_some(),
        };
        live.then_some(Role::Owner)
    }
}

#[async_trait]
impl ShareRepository for Store {
    async fn role(&self, account: Uuid, target: Shared) -> DomainResult<Option<(Uuid, Role)>> {
        Ok(self.read(|data| data.role(account, target).map(|role| (account, role))))
    }

    async fn project_of(&self, work: Uuid) -> DomainResult<Option<Uuid>> {
        Ok(self.read(|data| data.work.get(work).map(|row| row.parent.project_id())))
    }

    async fn shared(&self, _account: Uuid) -> DomainResult<Vec<SharedItem>> {
        Ok(Vec::new())
    }

    async fn members(&self, _owner: Uuid, _target: Shared) -> DomainResult<Vec<Member>> {
        Ok(Vec::new())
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
        Ok(false)
    }

    async fn remove(&self, _owner: Uuid, _target: Shared, _account: Uuid) -> DomainResult<bool> {
        Ok(false)
    }

    async fn invitations(&self, _account: Uuid) -> DomainResult<Vec<Invitation>> {
        Ok(Vec::new())
    }

    async fn accept(&self, _account: Uuid, _invitation: Uuid) -> DomainResult<bool> {
        Ok(false)
    }

    async fn decline(&self, _account: Uuid, _invitation: Uuid) -> DomainResult<bool> {
        Ok(false)
    }
}
