//! Publish the first records of a project group together with the owner's private move.
//! A reservation survives an interrupted provider call, but never a successful publication.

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
    async fn lock_audience(
        &self,
        plan: &ProjectPublication,
    ) -> DomainResult<Transaction<'static, Postgres>> {
        let owner = plan.account.id;
        let mut tx = self.pool.begin_write(owner).await?;
        sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE")
            .bind(owner)
            .fetch_one(&mut *tx)
            .await
            .map_err(failed)?;
        sqlx::query(LOCK_SPACES)
            .bind(vec![owner, plan.goal.id, plan.project.id])
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        let current = sqlx::query_as::<_, SpaceRow>(SPACES)
            .bind(owner)
            .fetch_all(&mut *tx)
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
        .fetch_all(&mut *tx)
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
        Ok(tx)
    }

    /// Check the observed audience both before staging any keys and at publication.
    pub async fn reserve_project_group(&self, plan: &ProjectPublication) -> DomainResult<()> {
        let mut tx = self.lock_audience(plan).await?;
        sqlx::query("INSERT INTO pending_project_groups (id,owner_id,kid) VALUES ($1,$2,$3)")
            .bind(plan.project.id)
            .bind(plan.account.id)
            .bind(&plan.kid)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    pub async fn publish_project(
        &self,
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
        let mut tx = self.lock_audience(plan).await?;
        sqlx::query("DELETE FROM pending_project_groups WHERE id=$1 AND owner_id=$2 AND kid=$3 RETURNING id")
            .bind(group).bind(owner).bind(&plan.kid)
            .fetch_optional(&mut *tx).await.map_err(failed)?.ok_or_else(changed)?;
        sqlx::query(
            "INSERT INTO sealed_spaces(id, owner_id, history, kind, record_id, goal_id)
                     VALUES ($1,$2,$3,'project',$4,$5)",
        )
        .bind(group)
        .bind(owner)
        .bind(plan.project.history)
        .bind(id)
        .bind(goal)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if !write(
            &mut tx,
            &changes.iter().collect(),
            Some(self.sealed_max_bytes),
        )
        .await?
        {
            return Err(changed());
        }
        tx.commit().await.map_err(failed)
    }

    pub async fn pending_groups(&self) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar("SELECT id FROM pending_project_groups")
            .fetch_all(&self.pool)
            .await
            .map_err(failed)
    }

    /// Lock the marker so even a lost COMMIT response cannot undo a published group.
    pub async fn unpublished_group(&self, group: Uuid) -> DomainResult<Option<(Uuid, String)>> {
        sqlx::query_as(
            "SELECT owner_id,kid FROM pending_project_groups
            WHERE id=$1 AND NOT EXISTS (SELECT FROM sealed_spaces WHERE id=$1) FOR UPDATE",
        )
        .bind(group)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)
    }

    pub async fn forget_pending_group(
        &self,
        group: Uuid,
        owner: Uuid,
        kid: &str,
    ) -> DomainResult<()> {
        sqlx::query("DELETE FROM pending_project_groups WHERE id=$1 AND owner_id=$2 AND kid=$3")
            .bind(group)
            .bind(owner)
            .bind(kid)
            .execute(&self.pool)
            .await
            .map_err(failed)?;
        Ok(())
    }
}
