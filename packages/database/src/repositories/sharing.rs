//! Memberships of goals and projects. Whether the caller may do something is decided in
//! `SharingService`; each statement here is limited to one owner's target or one account.

use async_trait::async_trait;
use milestones_core::domains::sharing::limit::MAX_PENDING;
use milestones_core::{
    DomainError, DomainResult, Invitation, Member, NewMember, Role, ShareRepository, Shared,
    SharedItem,
};
use sqlx::{Executor, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::{OwnerWrite, lock_invitation_accounts};
use crate::repositories::sealed::IS_ENCRYPTED;

// Someone in both a project and its goal has the higher of the two roles.
macro_rules! highest_first {
    () => {
        "array_position(ARRAY['owner', 'editor', 'viewer'], role)"
    };
}

const PROJECT_ROLE: &str = concat!(
    "SELECT a.owner_id, a.role FROM project_access a
     JOIN records r ON r.owner_id = a.owner_id AND r.id = a.project_id AND r.kind = 'project'
     WHERE a.account_id = $1 AND a.project_id = $2 AND r.deleted_at IS NULL ORDER BY ",
    highest_first!(),
    " LIMIT 1"
);

const GOAL_ROLE: &str = "SELECT r.owner_id, COALESCE(m.role, 'owner') AS role FROM records r
     LEFT JOIN members m ON m.record_id = r.id AND m.account_id = $1 AND m.accepted_at IS NOT NULL
     WHERE r.id = $2 AND r.kind = 'goal' AND r.deleted_at IS NULL
       AND (r.owner_id = $1 OR m.account_id IS NOT NULL)";

const SHARED: &str = concat!(
    "SELECT r.kind, r.id, m.owner_id, m.role FROM members m
     JOIN records r ON r.owner_id = m.owner_id AND r.id = m.record_id
     WHERE m.account_id = $1 AND m.kind = 'goal' AND m.accepted_at IS NOT NULL
       AND r.deleted_at IS NULL
     UNION ALL
     SELECT * FROM (
       SELECT DISTINCT ON (a.project_id) 'project', a.project_id, a.owner_id, a.role
       FROM project_access a
       JOIN records r ON r.owner_id = a.owner_id AND r.id = a.project_id AND r.kind = 'project'
       WHERE a.account_id = $1 AND a.owner_id <> $1 AND r.deleted_at IS NULL
       ORDER BY a.project_id, ",
    highest_first!(),
    ") projects"
);

// The owner can change a direct grant independently of the role inherited from the goal.
const MEMBERS: &str = "SELECT m.account_id, m.role,
       CASE WHEN m.accepted_at IS NULL THEN m.invited_as END AS invited_as,
       m.record_id <> $2 AS inherited
     FROM members m
     WHERE m.owner_id = $1 AND (m.record_id = $2 OR (m.accepted_at IS NOT NULL
       AND m.record_id = (SELECT p.goal_id FROM projects p WHERE p.owner_id = $1 AND p.id = $2)))
     ORDER BY m.created_at, m.account_id, inherited";

// A concurrent tombstone must see this grant or finish first and exclude the invitation.
// FOR KEY SHARE would allow the non-key update of deleted_at.
const INVITE: &str = "INSERT INTO members (owner_id, record_id, kind, account_id, role, invited_as)
     SELECT owner_id, id, kind, $4, $5, $6 FROM records
     WHERE owner_id = $1 AND id = $2 AND kind = $3 AND deleted_at IS NULL
     FOR SHARE
     ON CONFLICT (record_id, account_id) DO NOTHING";

const SET_ROLE: &str =
    "UPDATE members SET role = $4 WHERE owner_id = $1 AND record_id = $2 AND account_id = $3";

const REMOVE: &str =
    "DELETE FROM members WHERE owner_id = $1 AND record_id = $2 AND account_id = $3";

const UNASSIGN: &str = "DELETE FROM work_assignees w WHERE w.owner_id = $1 AND w.account_id = $2
     AND NOT EXISTS (SELECT 1 FROM project_access a WHERE a.owner_id = w.owner_id
       AND a.project_id = w.project_id AND a.account_id = w.account_id)";

// Everyone in the goal or project follows its owner's cursor, so a change of people reaches them.
const NOTIFY: &str = "INSERT INTO owner_changes (owner_id, revision) VALUES ($1, 1)
     ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1";

const INVITATIONS: &str =
    "SELECT m.id, m.kind, m.record_id, m.owner_id, m.role, COALESCE(p.title, g.title) AS title
     FROM members m
     JOIN records r ON r.owner_id = m.owner_id AND r.id = m.record_id
     LEFT JOIN projects p ON p.owner_id = m.owner_id AND p.id = m.record_id
     LEFT JOIN goals g ON g.owner_id = m.owner_id AND g.id = m.record_id
     WHERE m.account_id = $1 AND m.accepted_at IS NULL AND r.deleted_at IS NULL
     ORDER BY m.created_at, m.id LIMIT $2";

/// Serialize admissions for one recipient. The count must use a fresh statement
/// snapshot after waiting for any earlier invitation to commit.
pub(super) async fn reserve_invitation(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
) -> DomainResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"minv"))
        .bind(recipient)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
            SELECT 1 FROM members WHERE account_id = $1 AND accepted_at IS NULL
            UNION ALL
            SELECT 1 FROM sealed_members WHERE account_id = $1 AND accepted_at IS NULL
            LIMIT $2
         ) pending",
    )
    .bind(recipient)
    .bind(MAX_PENDING)
    .fetch_one(&mut **tx)
    .await
    .map_err(failed)?;
    if pending >= MAX_PENDING {
        return Err(DomainError::business_rule(
            "This person has too many open invitations.",
            "TOO_MANY_INVITATIONS",
        ));
    }
    Ok(())
}

const INVITATION_OWNER: &str =
    "SELECT owner_id FROM members WHERE account_id = $1 AND id = $2 AND accepted_at IS NULL";

const ACCEPT: &str = "UPDATE members m SET accepted_at = now() FROM records r
     WHERE m.account_id = $1 AND m.id = $2 AND m.accepted_at IS NULL
       AND m.owner_id = $3
       AND r.owner_id = m.owner_id AND r.id = m.record_id AND r.deleted_at IS NULL
       AND NOT EXISTS (SELECT FROM sealed_accounts WHERE owner_id IN ($1, $3))
     RETURNING m.owner_id";

const DECLINE: &str =
    "DELETE FROM members WHERE account_id = $1 AND id = $2 AND accepted_at IS NULL";

/// Compare access under the exclusive owner lock. Pending invitations count because accepting
/// one grants the same audience access without another decision by the owner.
pub(super) async fn confirm_audience(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    source: Uuid,
    destination: Shared,
) -> DomainResult<()> {
    let extends: bool = sqlx::query_scalar(
        "WITH targets AS (
            SELECT id, goal_id FROM projects WHERE owner_id = $1 AND id IN ($2, $3)
         ), destination AS (
            SELECT account_id FROM members WHERE owner_id = $1 AND (
              record_id = $3 OR record_id = (SELECT goal_id FROM targets WHERE id = $3)
            )
         ), source AS (
            SELECT account_id FROM members WHERE owner_id = $1 AND (
              record_id = $2 OR record_id = (SELECT goal_id FROM targets WHERE id = $2)
            )
         )
         SELECT EXISTS (SELECT account_id FROM destination EXCEPT SELECT account_id FROM source)",
    )
    .bind(owner)
    .bind(source)
    .bind(destination.id())
    .fetch_one(&mut **tx)
    .await
    .map_err(failed)?;
    if extends {
        return Err(milestones_core::domains::sharing::sharing_confirmation_required());
    }
    Ok(())
}

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.sharing.failed", error)
}

/// Called after tombstoning a goal or project. The record stays for sync, so its
/// foreign key alone would leave both accepted members and pending invitations.
pub(super) async fn end_sharing(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    record: Uuid,
) -> DomainResult<()> {
    sqlx::query("DELETE FROM members WHERE owner_id = $1 AND record_id = $2")
        .bind(owner)
        .bind(record)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    Ok(())
}

async fn notify(tx: &mut Transaction<'_, Postgres>, owner: Uuid) -> DomainResult<()> {
    sqlx::query(NOTIFY)
        .bind(owner)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    Ok(())
}

fn role(value: &str) -> DomainResult<Role> {
    value
        .parse()
        .map_err(|error: String| DomainError::internal("database.sharing.role.invalid", error))
}

fn target(kind: &str, id: Uuid) -> DomainResult<Shared> {
    match kind {
        "goal" => Ok(Shared::Goal(id)),
        "project" => Ok(Shared::Project(id)),
        other => Err(DomainError::internal(
            "database.sharing.kind.invalid",
            other.to_owned(),
        )),
    }
}

#[derive(sqlx::FromRow)]
struct InvitationRow {
    id: Uuid,
    kind: String,
    record_id: Uuid,
    owner_id: Uuid,
    role: String,
    title: String,
}

#[derive(Clone, Debug)]
pub struct PgShareRepository {
    pool: PgPool,
}

impl PgShareRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

pub(super) async fn current_role<'a>(
    db: impl Executor<'a, Database = Postgres>,
    account: Uuid,
    target: Shared,
) -> DomainResult<Option<(Uuid, Role)>> {
    let query = match target {
        Shared::Goal(_) => GOAL_ROLE,
        Shared::Project(_) => PROJECT_ROLE,
    };
    sqlx::query_as::<_, (Uuid, String)>(query)
        .bind(account)
        .bind(target.id())
        .fetch_optional(db)
        .await
        .map_err(failed)?
        .map(|(owner, name)| Ok((owner, role(&name)?)))
        .transpose()
}

#[async_trait]
impl ShareRepository for PgShareRepository {
    async fn role(&self, account: Uuid, target: Shared) -> DomainResult<Option<(Uuid, Role)>> {
        current_role(&self.pool, account, target).await
    }

    async fn project_of(&self, work: Uuid) -> DomainResult<Option<Uuid>> {
        sqlx::query_scalar("SELECT project_id FROM work_items WHERE id = $1")
            .bind(work)
            .fetch_optional(&self.pool)
            .await
            .map_err(failed)
    }

    async fn shared(&self, account: Uuid) -> DomainResult<Vec<SharedItem>> {
        sqlx::query_as::<_, (String, Uuid, Uuid, String)>(SHARED)
            .bind(account)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|(kind, id, owner, name)| {
                Ok(SharedItem {
                    target: target(&kind, id)?,
                    owner,
                    role: role(&name)?,
                })
            })
            .collect()
    }

    async fn members(&self, owner: Uuid, target: Shared) -> DomainResult<Vec<Member>> {
        sqlx::query_as::<_, (Uuid, String, Option<String>, bool)>(MEMBERS)
            .bind(owner)
            .bind(target.id())
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|(account, name, invited_as, inherited)| {
                Ok(Member {
                    account,
                    role: role(&name)?,
                    invited_as,
                    inherited,
                })
            })
            .collect()
    }

    async fn invite(&self, owner: Uuid, target: Shared, member: &NewMember) -> DomainResult<bool> {
        let mut tx = self.pool.begin_session_write().await?;
        lock_invitation_accounts(&mut tx, member.account, owner).await?;
        let encrypted: bool = sqlx::query_scalar(IS_ENCRYPTED)
            .bind(member.account)
            .fetch_one(&mut *tx)
            .await
            .map_err(failed)?;
        if encrypted {
            return Err(DomainError::business_rule(
                "This person's account is encrypted. Turn on encryption to share with them.",
                "MEMBER_ENCRYPTED",
            ));
        }
        reserve_invitation(&mut tx, member.account).await?;
        let result = sqlx::query(INVITE)
            .bind(owner)
            .bind(target.id())
            .bind(target.kind())
            .bind(member.account)
            .bind(member.role.as_str())
            .bind(&member.invited_as)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(result.rows_affected() == 1)
    }

    async fn set_role(
        &self,
        owner: Uuid,
        target: Shared,
        account: Uuid,
        role: Role,
    ) -> DomainResult<bool> {
        let mut tx = self.pool.begin_write(owner).await?;
        let result = sqlx::query(SET_ROLE)
            .bind(owner)
            .bind(target.id())
            .bind(account)
            .bind(role.as_str())
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        notify(&mut tx, owner).await?;
        tx.commit().await.map_err(failed)?;
        Ok(result.rows_affected() == 1)
    }

    async fn remove(&self, owner: Uuid, target: Shared, account: Uuid) -> DomainResult<bool> {
        let mut tx = self.pool.begin_removal(owner, account).await?;
        let result = sqlx::query(REMOVE)
            .bind(owner)
            .bind(target.id())
            .bind(account)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        sqlx::query(UNASSIGN)
            .bind(owner)
            .bind(account)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        notify(&mut tx, owner).await?;
        tx.commit().await.map_err(failed)?;
        Ok(result.rows_affected() == 1)
    }

    async fn invitations(&self, account: Uuid) -> DomainResult<Vec<Invitation>> {
        sqlx::query_as::<_, InvitationRow>(INVITATIONS)
            .bind(account)
            .bind(MAX_PENDING)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|row| {
                Ok(Invitation {
                    id: row.id,
                    target: target(&row.kind, row.record_id)?,
                    owner: row.owner_id,
                    title: row.title,
                    role: role(&row.role)?,
                })
            })
            .collect()
    }

    async fn accept(&self, account: Uuid, invitation: Uuid) -> DomainResult<bool> {
        let mut tx = self.pool.begin_session_write().await?;
        let owner = sqlx::query_scalar::<_, Uuid>(INVITATION_OWNER)
            .bind(account)
            .bind(invitation)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failed)?;
        let Some(owner) = owner else {
            return Ok(false);
        };
        lock_invitation_accounts(&mut tx, account, owner).await?;
        let owner = sqlx::query_scalar::<_, Uuid>(ACCEPT)
            .bind(account)
            .bind(invitation)
            .bind(owner)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failed)?;
        let Some(owner) = owner else {
            return Ok(false);
        };
        notify(&mut tx, owner).await?;
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn decline(&self, account: Uuid, invitation: Uuid) -> DomainResult<bool> {
        let mut tx = self.pool.begin_write(account).await?;
        let result = sqlx::query(DECLINE)
            .bind(account)
            .bind(invitation)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(result.rows_affected() == 1)
    }
}
