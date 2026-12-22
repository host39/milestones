use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::{McpAction, McpGrant, McpOutcome, McpRepository, McpSettings};
use milestones_core::{DomainError, DomainResult, PaginatedResult, PaginationOptions};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone)]
pub struct PgMcpRepository(PgPool);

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
    id: Uuid,
    token_id: Uuid,
    record_id: Option<Uuid>,
    tool: String,
    outcome: String,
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
            occurred_at: Timestamp::from_microsecond(row.occurred_at)
                .map_err(|error| DomainError::internal("database.mcp.time.invalid", error))?,
        })
    }
}

impl PgMcpRepository {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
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
        let saved = sqlx::query(
            "INSERT INTO mcp_settings (owner_id, enabled, allow_destructive, project_ids)
             SELECT $1, $2, $3, $4
             WHERE $4::uuid[] IS NULL OR cardinality($4) = (
                 SELECT count(*) FROM records
                 WHERE owner_id = $1 AND kind = 'project' AND id = ANY($4) AND deleted_at IS NULL)
             ON CONFLICT (owner_id) DO UPDATE SET enabled = EXCLUDED.enabled,
                 allow_destructive = EXCLUDED.allow_destructive, project_ids = EXCLUDED.project_ids",
        )
        .bind(owner)
        .bind(settings.enabled)
        .bind(settings.allow_destructive)
        .bind(&settings.projects)
        .execute(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.settings.write.failed", error))?;
        Ok(saved.rows_affected() == 1)
    }

    async fn grant(&self, owner: Uuid) -> DomainResult<Option<McpGrant>> {
        let row = sqlx::query_as::<_, GrantRow>(
            "SELECT s.allow_destructive, s.project_ids IS NULL AS every_project, ARRAY(
                 SELECT r.id FROM records r
                 LEFT JOIN assistant_project_preferences a
                     ON a.owner_id = r.owner_id AND a.project_id = r.id
                 WHERE r.owner_id = s.owner_id AND r.kind = 'project' AND r.deleted_at IS NULL
                   AND (s.project_ids IS NULL OR r.id = ANY(s.project_ids))
                   AND a.excluded IS NOT TRUE
                 ORDER BY r.id) AS projects
             FROM mcp_settings s WHERE s.owner_id = $1 AND s.enabled",
        )
        .bind(owner)
        .fetch_optional(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.grant.failed", error))?;
        Ok(row.map(|row| McpGrant {
            projects: row.projects,
            every_project: row.every_project,
            allow_destructive: row.allow_destructive,
        }))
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
    ) -> DomainResult<()> {
        sqlx::query(
            "UPDATE mcp_actions SET outcome = $3, record_id = COALESCE($4, record_id)
             WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(id)
        .bind(outcome.as_str())
        .bind(record)
        .execute(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.mcp.action.finish.failed", error))?;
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
                        id, token_id, record_id, tool, outcome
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
