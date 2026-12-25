use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::{
    McpAction, McpGrant, McpOutcome, McpRepository, McpSettings, McpUndo,
};
use milestones_core::{DomainError, DomainResult, PaginatedResult, PaginationOptions};
use rsauth::{SealedField, Sealer};
use sqlx::types::JsonValue;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;

#[derive(Clone)]
pub struct PgMcpRepository(PgPool, Sealer);

pub const MCP_UNDO_FIELD: SealedField = SealedField::new("mcp-undo", "public.mcp_actions", "undo");

#[derive(sqlx::FromRow)]
struct SettingsRow {
    enabled: bool,
    allow_destructive: bool,
    project_ids: Option<Vec<Uuid>>,
}

#[derive(sqlx::FromRow)]
struct GrantRow {
    every_project: bool,
    allow_destructive: bool,
    projects: Vec<Uuid>,
}

#[derive(sqlx::FromRow)]
struct ActionRow {
    occurred_at: i64,
    undone_at: Option<i64>,
    can_undo: bool,
    id: Uuid,
    token_id: Uuid,
    record_id: Option<Uuid>,
    tool: String,
    outcome: String,
}

fn instant(at: i64) -> DomainResult<Timestamp> {
    Timestamp::from_microsecond(at)
        .map_err(|error| DomainError::internal("database.mcp.time.invalid", error))
}

/// Serialize issuance against disconnecting every token, even before an account has settings.
async fn lock_connections(tx: &mut Transaction<'_, Postgres>, owner: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO mcp_settings (owner_id, enabled, allow_destructive)
         VALUES ($1, false, false) ON CONFLICT DO NOTHING",
    )
    .bind(owner)
    .execute(&mut **tx)
    .await?;
    sqlx::query("SELECT owner_id FROM mcp_settings WHERE owner_id = $1 FOR UPDATE")
        .bind(owner)
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

impl TryFrom<ActionRow> for McpAction {
    type Error = DomainError;

    fn try_from(row: ActionRow) -> DomainResult<Self> {
        Ok(Self {
            id: row.id,
            token_id: row.token_id,
            record_id: row.record_id,
            tool: row.tool,
            outcome: match row.outcome.as_str() {
                "started" => McpOutcome::Started,
                "succeeded" => McpOutcome::Succeeded,
                "failed" => McpOutcome::Failed,
                _ => {
                    return Err(DomainError::internal(
                        "database.mcp.outcome.invalid",
                        "Unknown action outcome",
                    ));
                }
            },
            occurred_at: instant(row.occurred_at)?,
            can_undo: row.can_undo,
            undone_at: row.undone_at.map(instant).transpose()?,
        })
    }
}

impl PgMcpRepository {
    pub fn new(pool: PgPool, sealer: Sealer) -> Self {
        Self(pool, sealer)
    }

    /// Bound each run so retention cannot monopolize the installation's write load.
    pub async fn purge(&self, days: u16) -> sqlx::Result<u64> {
        let result = sqlx::query(
            "DELETE FROM mcp_actions WHERE id IN (
                 SELECT id FROM mcp_actions
                 WHERE occurred_at < now() - $1::integer * interval '24 hours'
                 ORDER BY occurred_at LIMIT 10000
             )",
        )
        .bind(i32::from(days))
        .execute(&self.0)
        .await?;
        Ok(result.rows_affected())
    }
}

#[async_trait]
impl McpRepository for PgMcpRepository {
    async fn settings(&self, owner: Uuid) -> DomainResult<Option<McpSettings>> {
        let row = sqlx::query_as::<_, SettingsRow>(
            "SELECT enabled, allow_destructive, project_ids FROM mcp_settings WHERE owner_id = $1",
        )
        .bind(owner)
        .fetch_optional(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.settings.read.failed", error))?;
        Ok(row.map(|row| McpSettings {
            enabled: row.enabled,
            allow_destructive: row.allow_destructive,
            projects: row.project_ids,
        }))
    }

    async fn save_settings(&self, owner: Uuid, settings: &McpSettings) -> DomainResult<bool> {
        let mut tx = self.0.begin_write(owner).await?;
        let saved = sqlx::query(
            "INSERT INTO mcp_settings (owner_id, enabled, allow_destructive, project_ids)
             SELECT $1, $2, $3, $4
             WHERE $4::uuid[] IS NULL OR cardinality($4) = (
                 SELECT count(*) FROM records
                 WHERE owner_id = $1 AND kind = 'project' AND id = ANY($4) AND deleted_at IS NULL)
                OR EXISTS (
                    SELECT FROM mcp_settings
                    WHERE owner_id = $1 AND project_ids IS NOT DISTINCT FROM $4)
             ON CONFLICT (owner_id) DO UPDATE SET enabled = EXCLUDED.enabled,
                 allow_destructive = EXCLUDED.allow_destructive, project_ids = EXCLUDED.project_ids",
        )
        .bind(owner)
        .bind(settings.enabled)
        .bind(settings.allow_destructive)
        .bind(&settings.projects)
        .execute(&mut *tx)
        .await
        .map_err(|error| DomainError::internal("database.mcp.settings.write.failed", error))?;
        tx.commit()
            .await
            .map_err(|error| DomainError::internal("database.mcp.settings.write.failed", error))?;
        Ok(saved.rows_affected() == 1)
    }

    async fn grant(&self, owner: Uuid, token: Uuid) -> DomainResult<Option<McpGrant>> {
        let row = sqlx::query_as::<_, GrantRow>(
            "SELECT c.allow_destructive, c.project_ids IS NULL AS every_project, ARRAY(
                 SELECT r.id FROM records r
                 LEFT JOIN assistant_project_preferences a
                     ON a.owner_id = r.owner_id AND a.project_id = r.id
                 WHERE r.owner_id = c.owner_id AND r.kind = 'project' AND r.deleted_at IS NULL
                   AND (c.project_ids IS NULL OR r.id = ANY(c.project_ids))
                   AND a.excluded IS NOT TRUE
                 ORDER BY r.id) AS projects
             FROM mcp_connections c JOIN mcp_settings s USING (owner_id)
             WHERE c.owner_id = $1 AND c.token_id = $2 AND NOT c.disconnected AND s.enabled",
        )
        .bind(owner)
        .bind(token)
        .fetch_optional(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.grant.failed", error))?;
        Ok(row.map(|row| McpGrant {
            projects: row.projects,
            every_project: row.every_project,
            allow_destructive: row.allow_destructive,
        }))
    }

    async fn record_connection(
        &self,
        owner: Uuid,
        token: Uuid,
        expires_at: i64,
        limits: &McpSettings,
        resume: bool,
    ) -> DomainResult<bool> {
        let failed = |error| DomainError::internal("database.mcp.connection.create.failed", error);
        let mut tx = self.0.begin().await.map_err(failed)?;
        lock_connections(&mut tx, owner).await.map_err(failed)?;
        sqlx::query("DELETE FROM mcp_connections WHERE owner_id = $1 AND expires_at <= now()")
            .bind(owner)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        sqlx::query(
            "UPDATE mcp_settings SET enabled = true WHERE owner_id = $1 AND ($2 OR NOT EXISTS (
                 SELECT FROM mcp_connections WHERE owner_id = $1 AND NOT disconnected))",
        )
        .bind(owner)
        .bind(resume)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        let saved = sqlx::query(
            "INSERT INTO mcp_connections (owner_id, token_id, expires_at, allow_destructive, project_ids)
             SELECT $1, $2, to_timestamp($3::bigint / 1000000.0), $4, $5
             WHERE $5::uuid[] IS NULL OR cardinality($5) = (
                 SELECT count(*) FROM records
                 WHERE owner_id = $1 AND kind = 'project' AND id = ANY($5) AND deleted_at IS NULL)",
        )
        .bind(owner)
        .bind(token)
        .bind(expires_at)
        .bind(limits.allow_destructive)
        .bind(&limits.projects)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if saved.rows_affected() != 1 {
            tx.rollback().await.map_err(failed)?;
            return Ok(false);
        }
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn connection_ids(&self, owner: Uuid) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar(
            "SELECT token_id FROM mcp_connections WHERE owner_id = $1 AND NOT disconnected",
        )
        .bind(owner)
        .fetch_all(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.connections.read.failed", error))
    }

    async fn connected(&self, owner: Uuid, token: Uuid) -> DomainResult<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM mcp_connections
             WHERE owner_id = $1 AND token_id = $2 AND NOT disconnected)",
        )
        .bind(owner)
        .bind(token)
        .fetch_one(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.connection.read.failed", error))
    }

    async fn disconnect(&self, owner: Uuid, token: Option<Uuid>) -> DomainResult<Vec<Uuid>> {
        let failed =
            |error| DomainError::internal("database.mcp.connections.disconnect.failed", error);
        let mut tx = self.0.begin().await.map_err(failed)?;
        lock_connections(&mut tx, owner).await.map_err(failed)?;
        if token.is_none() {
            sqlx::query("UPDATE mcp_settings SET enabled = false WHERE owner_id = $1")
                .bind(owner)
                .execute(&mut *tx)
                .await
                .map_err(failed)?;
        }
        let revoked = sqlx::query_scalar(
            "UPDATE mcp_connections SET disconnected = true
             WHERE owner_id = $1 AND ($2::uuid IS NULL OR token_id = $2) RETURNING token_id",
        )
        .bind(owner)
        .bind(token)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(revoked)
    }

    async fn forget_connection(&self, owner: Uuid, token: Uuid) -> DomainResult<()> {
        sqlx::query(
            "DELETE FROM mcp_connections WHERE owner_id = $1 AND token_id = $2 AND disconnected",
        )
        .bind(owner)
        .bind(token)
        .execute(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.connection.cleanup.failed", error))?;
        Ok(())
    }

    async fn own_projects(&self, owner: Uuid) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar(
            "SELECT id FROM records
             WHERE owner_id = $1 AND kind = 'project' AND deleted_at IS NULL ORDER BY id",
        )
        .bind(owner)
        .fetch_all(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.projects.failed", error))
    }

    async fn start_action(&self, owner: Uuid, action: &McpAction) -> DomainResult<()> {
        sqlx::query(
            "INSERT INTO mcp_actions (occurred_at, id, owner_id, token_id, record_id, tool, outcome)
             VALUES (to_timestamp($1::bigint / 1000000.0), $2, $3, $4, $5, $6, $7)",
        )
        .bind(action.occurred_at.as_microsecond())
        .bind(action.id)
        .bind(owner)
        .bind(action.token_id)
        .bind(action.record_id)
        .bind(&action.tool)
        .bind(action.outcome.as_str())
        .execute(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.action.start.failed", error))?;
        Ok(())
    }

    async fn finish_action(
        &self,
        owner: Uuid,
        id: Uuid,
        record: Option<Uuid>,
        outcome: McpOutcome,
        undo: Option<JsonValue>,
    ) -> DomainResult<()> {
        let failed = |error| DomainError::internal("database.mcp.action.finish.failed", error);
        let undo = undo
            .map(|value| serde_json::to_vec(&value))
            .transpose()
            .map_err(|error| DomainError::internal("database.mcp.undo.encode.failed", error))?
            .map(|value| {
                self.1
                    .seal(&MCP_UNDO_FIELD.at(rsauth::UserId::from(owner), id), &value)
            });
        sqlx::query(
            "UPDATE mcp_actions SET outcome = $3, record_id = COALESCE($4, record_id), undo = $5
             WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(id)
        .bind(outcome.as_str())
        .bind(record)
        .bind(undo)
        .execute(&self.0)
        .await
        .map_err(failed)?;
        Ok(())
    }

    async fn claim_undo(
        &self,
        owner: Uuid,
        id: Uuid,
        token: Option<Uuid>,
    ) -> DomainResult<Option<McpUndo>> {
        let error = |error| DomainError::internal("database.mcp.undo.claim.failed", error);
        let mut tx = self.0.begin().await.map_err(error)?;
        let row = sqlx::query_as::<_, (Option<Uuid>, Vec<u8>)>(
            "UPDATE mcp_actions SET undone_at = now()
             WHERE owner_id = $1 AND id = $2 AND ($3::uuid IS NULL OR token_id = $3)
               AND undo IS NOT NULL AND undone_at IS NULL
             RETURNING record_id, undo",
        )
        .bind(owner)
        .bind(id)
        .bind(token)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error)?;
        let undo = row
            .map(|(record_id, sealed)| -> DomainResult<_> {
                let plain = self
                    .1
                    .open(&MCP_UNDO_FIELD.at(rsauth::UserId::from(owner), id), &sealed)
                    .map_err(|error| {
                        DomainError::internal("database.mcp.undo.open.failed", error)
                    })?;
                let steps = serde_json::from_slice(&plain).map_err(|error| {
                    DomainError::internal("database.mcp.undo.decode.failed", error)
                })?;
                Ok(McpUndo { record_id, steps })
            })
            .transpose()?;
        tx.commit().await.map_err(error)?;
        Ok(undo)
    }

    async fn release_undo(&self, owner: Uuid, id: Uuid) -> DomainResult<()> {
        sqlx::query("UPDATE mcp_actions SET undone_at = NULL WHERE owner_id = $1 AND id = $2")
            .bind(owner)
            .bind(id)
            .execute(&self.0)
            .await
            .map_err(|error| DomainError::internal("database.mcp.undo.release.failed", error))?;
        Ok(())
    }

    async fn actions(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<McpAction>> {
        let failed = |error| DomainError::internal("database.mcp.actions.list.failed", error);
        let (total, rows) = tokio::try_join!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM mcp_actions WHERE owner_id = $1")
                .bind(owner)
                .fetch_one(&self.0),
            sqlx::query_as::<_, ActionRow>(
                "SELECT (extract(epoch FROM occurred_at) * 1000000)::bigint AS occurred_at,
                        (extract(epoch FROM undone_at) * 1000000)::bigint AS undone_at,
                        undo IS NOT NULL AND undone_at IS NULL AS can_undo, id, token_id, record_id, tool, outcome
                 FROM mcp_actions WHERE owner_id = $1
                 ORDER BY id DESC LIMIT $2 OFFSET $3",
            )
            .bind(owner)
            .bind(i64::from(page.limit))
            .bind(i64::from(page.offset))
            .fetch_all(&self.0),
        )
        .map_err(failed)?;
        Ok(PaginatedResult {
            items: rows
                .into_iter()
                .map(McpAction::try_from)
                .collect::<DomainResult<_>>()?,
            total: u64::try_from(total)
                .map_err(|error| DomainError::internal("database.mcp.count.invalid", error))?,
        })
    }
}
