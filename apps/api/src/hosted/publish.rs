//! Publish a fresh project group and its sealed records together.

use std::sync::Arc;

use milestones_client::HostedProject;
use milestones_contracts::sealed::SaveSealedRequest;
use milestones_core::domains::mcp::McpGrant;
use milestones_core::domains::sealed::{SealedService, SpaceScope};
use milestones_core::{DomainError, DomainResult, Role};
use milestones_database::repositories::with_mcp_write;
use milestones_middleware::{HttpError, TokenCaller};
use rsauth::{AuthError, ChangesInput, GroupChangeInput, Refusal};
use uuid::Uuid;

use crate::hosted::{Transport, Write, write_required};
use crate::routes::sealed;

impl Transport {
    pub(super) async fn project_access(
        &self,
        owner: Uuid,
    ) -> Result<(TokenCaller, Arc<McpGrant>), HttpError> {
        let Write::Mcp {
            caller, consent, ..
        } = &self.write
        else {
            return Err(write_required());
        };
        if !caller.writable || !consent.every_project || owner != self.principal.user_id.as_uuid() {
            return Err(write_required());
        }
        self.write.recheck(owner, &self.state.mcp).await?;
        Ok((*caller, Arc::clone(consent)))
    }

    pub(super) async fn publish(
        &self,
        project: HostedProject,
        records: SaveSealedRequest,
    ) -> Result<(), HttpError> {
        let HostedProject {
            publication: plan,
            keys,
            change,
            epoch,
        } = project;
        let owner = plan.account.id;
        let group = plan.project.id;
        let encryption = &self.state.encryption;
        let (caller, consent) = self.project_access(owner).await?;
        if !matches!(plan.project.scope, SpaceScope::Project { goal: Some(id),.. } if plan.goal.scope == SpaceScope::Goal(id))
            || [plan.account, plan.goal, plan.project]
                .iter()
                .any(|space| space.owner != owner || space.role != Role::Owner)
            || change.wrap.is_some()
            || keys.len() != plan.members.len()
            || plan
                .members
                .iter()
                .any(|(id, _)| !keys.iter().any(|(user, _)| user == id))
        {
            return Err(write_required());
        }
        let changes = records
            .changes
            .into_iter()
            .map(sealed::change)
            .collect::<DomainResult<Vec<_>>>()?;
        SealedService::check_spaces(owner, &changes, vec![plan.account, plan.project])?;
        let ids = [owner, group, plan.goal.id]
            .into_iter()
            .chain(keys.iter().map(|(id, _)| *id));
        let guard = encryption.gate.lock(ids, false).await?;
        let result = async {
            self.write.recheck(owner, &self.state.mcp).await?;
            self.auth
                .vault()
                .open_for_job(owner.into(), "milestones.mcp.move", async |job| {
                    let sharing = self.auth.sharing().for_job(job);
                    let goal = plan.goal.id.into();
                    let project = group.into();
                    let current = sharing.group(goal, Some(epoch)).await?;
                    if current.members.len() != keys.len() + 1
                        || !current
                            .members
                            .iter()
                            .any(|seat| seat.account == owner.into() && seat.accepted)
                    {
                        return Err(AuthError::SharingConflict.into());
                    }
                    for (id, key) in &keys {
                        if !current
                            .members
                            .iter()
                            .any(|seat| seat.account == (*id).into() && seat.accepted)
                        {
                            return Err(AuthError::SharingConflict.into());
                        }
                        let now = sharing.person((*id).into()).await?;
                        if key.scheme != now.scheme
                            || key.encryption != now.encryption.as_str()
                            || key.signing != now.signing.as_str()
                        {
                            return Err(AuthError::SharingConflict.into());
                        }
                    }
                    if changes.iter().any(|row| {
                        row.space == owner && row.content.kid != job.key().kid().as_str()
                    }) {
                        return Err(crate::sealed::refused(Refusal::OtherKey));
                    }

                    let mut edit = GroupChangeInput::new(group.to_string(), true);
                    edit.headers = vec![(change.header, change.signature)];
                    edit.grants = change
                        .grants
                        .into_iter()
                        .map(|grant| (grant.account, grant.sealed))
                        .collect();
                    let input = ChangesInput::new(change.proof, vec![edit], Vec::new());
                    with_mcp_write(owner, caller.token_id, consent, async {
                        let mut tx = encryption.records.begin_project_publication(owner).await?;
                        let publish: Result<(), HttpError> = async {
                            let mut sharing = self.auth.sharing_on(&mut tx);
                            sharing.change_groups_for(job, &input).await?;
                            sharing.lock(&[goal, project]).await?;
                            let places =
                                sharing.memberships(owner.into(), &[goal, project]).await?;
                            if !places.iter().any(|place| {
                                place.group == goal && place.manager && place.epoch == epoch
                            }) || !places.iter().any(|place| {
                                place.group == project
                                    && place.manager
                                    && place.epoch == 1
                                    && place.kid.as_str() == plan.kid
                            }) {
                                return Err(AuthError::SharingConflict.into());
                            }
                            for (id, _) in &keys {
                                let accepted = sharing.memberships((*id).into(), &[goal]).await?;
                                if !accepted
                                    .iter()
                                    .any(|place| place.group == goal && !place.manager)
                                {
                                    return Err(AuthError::SharingConflict.into());
                                }
                            }
                            encryption
                                .records
                                .publish_project(&mut tx, &plan, &changes)
                                .await?;
                            Ok(())
                        }
                        .await;
                        if let Err(error) = publish {
                            if tx.rollback().await.is_err() {
                                tracing::warn!("api.hosted.project.rollback.failed");
                            }
                            return Err(error);
                        }
                        tx.commit().await.map_err(|error| {
                            DomainError::internal("api.hosted.project.commit.failed", error)
                        })?;
                        Ok(())
                    })
                    .await
                })
                .await
        }
        .await;
        if guard.release().await.is_err() {
            tracing::warn!("api.encryption.write-lock.release.failed");
        }
        result
    }
}
