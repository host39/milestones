//! Create only a fresh project group. No planning records refer to it until commit.

use std::sync::Arc;

use milestones_client::HostedProject;
use milestones_contracts::sealed::SaveSealedRequest;
use milestones_core::domains::mcp::McpGrant;
use milestones_core::domains::sealed::{SealedService, SpaceScope};
use milestones_core::{DomainResult, Role};
use milestones_database::repositories::with_mcp_write;
use milestones_middleware::{HttpError, TokenCaller};
use rsauth::{AuthError, GroupInput};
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
        let spaces =
            SealedService::check_spaces(owner, &changes, vec![plan.account, plan.project])?;
        // Key mutations take the exclusive side of this gate. The reservation and
        // publication transactions never hold a shared-pool connection across RSAuth.
        let ids = [owner, group, plan.goal.id]
            .into_iter()
            .chain(keys.iter().map(|(id, _)| *id));
        let guard = encryption.gate.lock(ids, false).await?;
        with_mcp_write(
            owner,
            caller.token_id,
            Arc::clone(&consent),
            encryption.records.reserve_project_group(&plan),
        )
        .await?;
        let result: Result<(), HttpError> = async {
            self.write.recheck(owner, &self.state.mcp).await?;
            self.auth
                .vault()
                .open_for_job(owner.into(), "milestones.mcp.move", async |job| {
                    let sharing = self.auth.sharing().for_job(job);
                    let current = sharing.group(plan.goal.id.into(), Some(epoch)).await?.group;
                    if current.epoch != epoch
                        || current.members.len() != keys.len() + 1
                        || !current
                            .member(owner.into())
                            .is_some_and(|seat| seat.manager && seat.accepted)
                    {
                        return Err(AuthError::SharingConflict);
                    }
                    for (id, key) in &keys {
                        if !current
                            .member((*id).into())
                            .is_some_and(|seat| seat.accepted && !seat.manager)
                        {
                            return Err(AuthError::SharingConflict);
                        }
                        let now = sharing.person((*id).into()).await?;
                        if key.scheme != now.scheme
                            || key.encryption != now.encryption.as_str()
                            || key.signing != now.signing.as_str()
                        {
                            return Err(AuthError::SharingConflict);
                        }
                    }
                    let grants = change
                        .grants
                        .into_iter()
                        .map(|grant| (grant.account, grant.sealed))
                        .collect();
                    let input =
                        GroupInput::new(change.header, change.signature, change.proof, grants);
                    let created = sharing.create(input).await?.group;
                    if created.id.as_uuid() != group
                        || created.kid.as_str() != plan.kid
                        || created.epoch != 1
                    {
                        return Err(AuthError::SharingConflict);
                    }
                    Ok(())
                })
                .await?;
            encryption.require_manager(owner, group).await?;
            encryption.admit(owner, &spaces, &changes).await?;
            self.write.recheck(owner, &self.state.mcp).await?;
            with_mcp_write(
                owner,
                caller.token_id,
                consent,
                encryption.records.publish_project(&plan, &changes),
            )
            .await?;
            Ok(())
        }
        .await;
        if result.is_err()
            && (guard.release().await.is_err()
                || encryption.discard_unpublished(group).await.is_err())
        {
            tracing::warn!("api.hosted.project.cleanup_pending");
        }
        result
    }
}
