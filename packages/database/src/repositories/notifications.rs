//! What each account is told. `Notice` writes in the transaction of the change it reports.

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    DomainError, DomainResult, NOTIFICATION_DAYS, Notification, NotificationKind,
    NotificationRepository, NotificationSettings, PaginatedResult, PaginationOptions, mentions,
};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;

// Nobody hears of their own work, of projects they cannot open, or of what they turned off.
const NOTIFY: &str = "INSERT INTO notifications
       (account_id, actor_id, owner_id, project_id, work_id, kind, created_at)
     SELECT DISTINCT a.account_id, $1, a.owner_id, a.project_id, $4, $5, $6
     FROM project_access a
     LEFT JOIN notification_settings s ON s.account_id = a.account_id
     WHERE a.owner_id = $2 AND a.project_id = $3 AND a.account_id = ANY($7)
       AND a.account_id <> $1
       AND COALESCE(
         CASE $5 WHEN 'assigned' THEN s.assigned WHEN 'mentioned' THEN s.mentioned
           ELSE s.commented END, true)
       AND NOT EXISTS (SELECT 1 FROM muted_projects m
         WHERE m.account_id = a.account_id AND m.project_id = a.project_id)
     RETURNING account_id";

const VISIBLE: &str = " FROM notifications n
     JOIN work_items w ON w.id = n.work_id
     JOIN records r ON r.owner_id = w.owner_id AND r.id = w.id AND r.kind = w.kind
     JOIN projects p ON p.id = w.project_id
     JOIN records pr ON pr.owner_id = p.owner_id AND pr.id = p.id AND pr.kind = p.kind
     WHERE n.account_id = $1 AND (NOT $2 OR NOT n.is_read)
       AND r.deleted_at IS NULL AND pr.deleted_at IS NULL
       AND EXISTS (SELECT 1 FROM project_access a WHERE a.owner_id = w.owner_id
         AND a.project_id = w.project_id AND a.account_id = n.account_id)";

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.notifications.failed", error)
}

/// A change to a task or subtask that other people may want to know about.
#[derive(Clone, Copy)]
pub(crate) struct Notice {
    pub actor: Uuid,
    pub owner: Uuid,
    pub project: Uuid,
    pub work: Uuid,
    pub at: Timestamp,
}

impl Notice {
    /// Returns who was told.
    pub(crate) async fn tell(
        self,
        tx: &mut Transaction<'_, Postgres>,
        kind: NotificationKind,
        accounts: &[Uuid],
    ) -> DomainResult<Vec<Uuid>> {
        if accounts.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query_scalar(NOTIFY)
            .bind(self.actor)
            .bind(self.owner)
            .bind(self.project)
            .bind(self.work)
            .bind(kind.as_str())
            .bind(self.at.as_microsecond())
            .bind(accounts)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)
    }

    /// Tells the people whose `@username` is in the text but was not in the previous one.
    pub(crate) async fn mention(
        self,
        tx: &mut Transaction<'_, Postgres>,
        text: &str,
        previous: &str,
    ) -> DomainResult<Vec<Uuid>> {
        let known = mentions(previous);
        let names: Vec<String> = mentions(text)
            .into_iter()
            .filter(|name| !known.contains(name))
            .collect();
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let accounts: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM auth.accounts_named($1) WHERE is_active")
                .bind(names)
                .fetch_all(&mut **tx)
                .await
                .map_err(failed)?;
        self.tell(tx, NotificationKind::Mentioned, &accounts).await
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    actor_id: Uuid,
    project_id: Uuid,
    project_title: String,
    work_id: Uuid,
    title: String,
    is_read: bool,
    created_at: i64,
}

impl TryFrom<Row> for Notification {
    type Error = DomainError;

    fn try_from(row: Row) -> DomainResult<Self> {
        Ok(Self {
            id: row.id,
            kind: row.kind.parse().map_err(|error: String| {
                DomainError::internal("database.notifications.kind.invalid", error)
            })?,
            actor: row.actor_id,
            project: row.project_id,
            project_title: row.project_title,
            work: row.work_id,
            work_title: row.title,
            read: row.is_read,
            created_at: Timestamp::from_microsecond(row.created_at).map_err(|error| {
                DomainError::internal("database.notifications.timestamp", error)
            })?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct PgNotificationRepository {
    pool: PgPool,
}

impl PgNotificationRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn purge(&self) -> sqlx::Result<u64> {
        let result = sqlx::query(
            "DELETE FROM notifications WHERE id IN (
               SELECT id FROM notifications
               WHERE created_at < (extract(epoch FROM now()) * 1000000)::bigint - $1
               ORDER BY created_at LIMIT 10000)",
        )
        .bind(NOTIFICATION_DAYS * 86_400_000_000)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }
}

#[async_trait]
impl NotificationRepository for PgNotificationRepository {
    async fn list(
        &self,
        account: Uuid,
        unread: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Notification>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failed)?;
        let total = sqlx::QueryBuilder::<Postgres>::new("SELECT COUNT(*)")
            .push(VISIBLE)
            .build_query_scalar::<i64>()
            .bind(account)
            .bind(unread)
            .fetch_one(&mut *tx)
            .await
            .map_err(failed)?;
        let rows = sqlx::QueryBuilder::<Postgres>::new(
            "SELECT n.id, n.kind, n.actor_id, w.project_id, p.title AS project_title, n.work_id,
               w.title, n.is_read, n.created_at",
        )
        .push(VISIBLE)
        .push(" ORDER BY n.created_at DESC, n.id DESC LIMIT $3 OFFSET $4")
        .build_query_as::<Row>()
        .bind(account)
        .bind(unread)
        .bind(i64::from(page.limit))
        .bind(i64::from(page.offset))
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(PaginatedResult {
            items: rows
                .into_iter()
                .map(Notification::try_from)
                .collect::<DomainResult<_>>()?,
            total: u64::try_from(total)
                .map_err(|error| DomainError::internal("database.notifications.count", error))?,
        })
    }

    async fn set_read(&self, account: Uuid, id: Uuid, read: bool) -> DomainResult<bool> {
        let mut tx = self.pool.begin_write(account).await?;
        let result =
            sqlx::query("UPDATE notifications SET is_read = $3 WHERE account_id = $1 AND id = $2")
                .bind(account)
                .bind(id)
                .bind(read)
                .execute(&mut *tx)
                .await
                .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(result.rows_affected() == 1)
    }

    async fn read_all(&self, account: Uuid) -> DomainResult<()> {
        let mut tx = self.pool.begin_write(account).await?;
        sqlx::query(
            "UPDATE notifications SET is_read = true WHERE account_id = $1 AND NOT is_read",
        )
        .bind(account)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn settings(&self, account: Uuid) -> DomainResult<NotificationSettings> {
        let (assigned, mentioned, commented, muted) = sqlx::query_as::<_, (bool, bool, bool, Vec<Uuid>)>(
            "SELECT COALESCE(s.assigned, true), COALESCE(s.mentioned, true), COALESCE(s.commented, true),
               ARRAY(SELECT project_id FROM muted_projects WHERE account_id = $1 ORDER BY project_id)
             FROM (SELECT 1) one LEFT JOIN notification_settings s ON s.account_id = $1",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .map_err(failed)?;
        Ok(NotificationSettings {
            assigned,
            mentioned,
            commented,
            muted,
        })
    }

    async fn save_settings(
        &self,
        account: Uuid,
        settings: &NotificationSettings,
    ) -> DomainResult<()> {
        let mut tx = self.pool.begin_write(account).await?;
        sqlx::query(
            "INSERT INTO notification_settings (account_id, assigned, mentioned, commented)
             VALUES ($1, $2, $3, $4) ON CONFLICT (account_id) DO UPDATE
             SET assigned = $2, mentioned = $3, commented = $4",
        )
        .bind(account)
        .bind(settings.assigned)
        .bind(settings.mentioned)
        .bind(settings.commented)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        sqlx::query("DELETE FROM muted_projects WHERE account_id = $1 AND project_id <> ALL($2)")
            .bind(account)
            .bind(&settings.muted)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        sqlx::query(
            "INSERT INTO muted_projects (account_id, project_id)
             SELECT DISTINCT account_id, project_id FROM project_access
             WHERE account_id = $1 AND project_id = ANY($2) ON CONFLICT DO NOTHING",
        )
        .bind(account)
        .bind(&settings.muted)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }
}
