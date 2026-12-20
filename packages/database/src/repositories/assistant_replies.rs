use milestones_core::{DomainError, DomainResult};
use sqlx::PgPool;
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;

const RETAINED_REPLIES: i64 = 20;

pub struct PgAssistantReplies(PgPool);

#[derive(sqlx::FromRow)]
pub struct SavedReply {
    pub id: Uuid,
    pub created_at: String,
    pub prompt: String,
    pub reply: String,
}

impl PgAssistantReplies {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    pub async fn list(&self, owner: Uuid) -> DomainResult<Vec<SavedReply>> {
        sqlx::query_as(
            r#"SELECT id, prompt, reply,
                   to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS created_at
               FROM assistant_replies WHERE owner_id=$1
               ORDER BY created_at DESC, id DESC LIMIT $2"#,
        )
        .bind(owner)
        .bind(RETAINED_REPLIES)
        .fetch_all(&self.0)
        .await
        .map_err(|error| DomainError::internal("database.assistant-replies.list.failed", error))
    }

    pub async fn save(&self, owner: Uuid, id: Uuid, prompt: &str, reply: &str) -> DomainResult<()> {
        let failed = |error| DomainError::internal("database.assistant-replies.save.failed", error);
        let mut tx = self.0.begin_exclusive_write(owner).await.map_err(failed)?;
        sqlx::query(
            "INSERT INTO assistant_replies (owner_id,id,prompt,reply)
             VALUES ($1,$2,$3,$4) ON CONFLICT (owner_id,id) DO NOTHING",
        )
        .bind(owner)
        .bind(id)
        .bind(prompt)
        .bind(reply)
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
        .bind(RETAINED_REPLIES)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    pub async fn clear(&self, owner: Uuid) -> DomainResult<()> {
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
