use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    AssistantReply, AssistantReplyRepository, DomainError, DomainResult, RETAINED_REPLIES,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;

const RETAINED: i64 = RETAINED_REPLIES as i64;

pub struct PgAssistantReplies(PgPool);

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    created_at: i64,
    prompt: String,
    reply: String,
}

impl PgAssistantReplies {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }
}

impl TryFrom<Row> for AssistantReply {
    type Error = jiff::Error;

    fn try_from(row: Row) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            created_at: Timestamp::from_microsecond(row.created_at)?,
            prompt: row.prompt,
            reply: row.reply,
        })
    }
}

#[async_trait]
impl AssistantReplyRepository for PgAssistantReplies {
    async fn list(&self, owner: Uuid) -> DomainResult<Vec<AssistantReply>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, prompt, reply,
                    (extract(epoch FROM created_at) * 1000000)::bigint AS created_at
             FROM assistant_replies WHERE owner_id=$1
             ORDER BY created_at DESC, id DESC LIMIT $2",
        )
        .bind(owner)
        .bind(RETAINED)
        .fetch_all(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.assistant-replies.list.failed", error))?;
        rows.into_iter()
            .map(AssistantReply::try_from)
            .collect::<Result<_, _>>()
            .map_err(|error| DomainError::internal("database.assistant-replies.invalid", error))
    }

    async fn save(&self, owner: Uuid, reply: AssistantReply) -> DomainResult<()> {
        let failed = |error| DomainError::internal("database.assistant-replies.save.failed", error);
        let mut tx = self.0.begin_exclusive_write(owner).await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO assistant_replies (owner_id,id,prompt,reply,created_at)
             VALUES ($1,$2,$3,$4,'epoch'::timestamptz + $5 * interval '1 microsecond')
             ON CONFLICT (owner_id,id) DO NOTHING",
        )
        .bind(owner)
        .bind(reply.id)
        .bind(reply.prompt)
        .bind(reply.reply)
        .bind(reply.created_at.as_microsecond())
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        sqlx::query(
            "DELETE FROM assistant_replies WHERE owner_id=$1 AND id IN (
                 SELECT id FROM assistant_replies WHERE owner_id=$1
                 ORDER BY created_at DESC, id DESC OFFSET $2
             )",
        )
        .bind(owner)
        .bind(RETAINED)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn clear(&self, owner: Uuid) -> DomainResult<()> {
        let failed =
            |error| DomainError::internal("database.assistant-replies.clear.failed", error);
        let mut tx = self.0.begin_exclusive_write(owner).await.map_err(failed)?;
        sqlx::query("DELETE FROM assistant_replies WHERE owner_id=$1")
            .bind(owner)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }
}
