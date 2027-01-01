//! Publish the first records of a project group together with the owner's private move.

use milestones_core::domains::sealed::{
    ProjectPublication, RecordKind, SealedChange, Space, SpaceScope,
};
use milestones_core::{DomainError, DomainResult, Role};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;
use crate::repositories::sealed::{
    LOCK_SPACES, PgSealedRepository, SPACES, SpaceRow, failed, write,
};

fn changed() -> DomainError {
    DomainError::business_rule(
        "Project sharing changed. Refresh and try again.",
        "SHARING_UNAVAILABLE",
    )
}

impl PgSealedRepository {
    pub async fn begin_project_publication(
        &self,
        owner: Uuid,
    ) -> DomainResult<Transaction<'static, Postgres>> {
        self.pool.begin_write(owner).await
    }

    async fn lock_audience(
        tx: &mut Transaction<'_, Postgres>,
        plan: &ProjectPublication,
    ) -> DomainResult<()> {
        let owner = plan.account.id;
        sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE")
            .bind(owner)
            .fetch_one(&mut **tx)
            .await
            .map_err(failed)?;
        sqlx::query(LOCK_SPACES)
            .bind(vec![owner, plan.goal.id, plan.project.id])
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        let current = sqlx::query_as::<_, SpaceRow>(SPACES)
            .bind(owner)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?
            .into_iter()
            .map(Space::try_from)
            .collect::<DomainResult<Vec<_>>>()?;
        if !current.contains(&plan.account)
            || !current.contains(&plan.goal)
            || current.iter().any(|space| {
                space.id == plan.project.id
                    || (space.owner == owner && space.scope.shared() == plan.project.scope.shared())
            })
        {
            return Err(changed());
        }
        let members: Vec<(Uuid, String, bool)> = sqlx::query_as(
            "SELECT account_id,role,accepted_at IS NOT NULL FROM sealed_members
             WHERE space_id=$1 ORDER BY account_id FOR SHARE",
        )
        .bind(plan.goal.id)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?;
        if members.len() != plan.members.len()
            || members.iter().any(|(id, role, joined)| {
                !joined
                    || !plan
                        .members
                        .iter()
                        .any(|(account, expected)| account == id && expected.as_str() == role)
            })
        {
            return Err(changed());
        }
        Ok(())
    }

    pub async fn publish_project(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        plan: &ProjectPublication,
        changes: &[SealedChange],
    ) -> DomainResult<()> {
        let SpaceScope::Project {
            id,
            goal: Some(goal),
        } = plan.project.scope
        else {
            return Err(changed());
        };
        let owner = plan.account.id;
        let group = plan.project.id;
        let includes = |space, kind, id, removed| {
            changes.iter().any(|row| {
                row.space == space && row.kind == kind && row.id == id && row.removed == removed
            })
        };
        if plan.goal.scope != SpaceScope::Goal(goal)
            || [plan.account, plan.goal, plan.project]
                .iter()
                .any(|space| space.owner != owner || space.role != Role::Owner)
            || !includes(owner, RecordKind::Inbox, owner, false)
            || !includes(owner, RecordKind::Project, id, true)
            || !includes(group, RecordKind::Project, id, false)
            || changes.iter().any(|row| {
                row.space != owner
                    && (row.space != group
                        || row.version != 1
                        || row.removed
                        || row.content.kid != plan.kid)
            })
        {
            return Err(changed());
        }
        Self::lock_audience(tx, plan).await?;
        sqlx::query(
            "INSERT INTO sealed_spaces(id, owner_id, history, kind, record_id, goal_id)
                     VALUES ($1,$2,$3,'project',$4,$5)",
        )
        .bind(group)
        .bind(owner)
        .bind(plan.project.history)
        .bind(id)
        .bind(goal)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        if write(tx, &changes.iter().collect(), Some(self.sealed_max_bytes))
            .await?
            .is_none()
        {
            return Err(changed());
        }
        Ok(())
    }
}
