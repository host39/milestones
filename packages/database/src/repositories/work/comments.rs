use jiff::Timestamp;
use milestones_core::{
    CommentScope, DomainError, DomainResult, NotificationKind, PaginatedResult, PaginationOptions,
    TaskComment, WorkParent,
};
use uuid::Uuid;

use crate::repositories::notifications::Notice;
use crate::repositories::work::PgWorkRepository;

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.task.comments.failed", error)
}

impl PgWorkRepository {
    pub(super) async fn comment_page(
        &self,
        scope: CommentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<TaskComment>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failed)?;
        Self::require_live_top_level_task(&mut tx, scope.owner, scope.project, scope.task, true)
            .await?;
        let total = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM task_comments WHERE owner_id = $1 AND project_id = $2 AND task_id = $3",
        )
        .bind(scope.owner).bind(scope.project).bind(scope.task)
        .fetch_one(&mut *tx).await.map_err(failed)?;
        let rows = sqlx::query_as::<_, (Uuid, Uuid, String, i64)>(
            "SELECT id, author_id, body, created_at FROM task_comments
             WHERE owner_id = $1 AND project_id = $2 AND task_id = $3
             ORDER BY created_at DESC, id DESC LIMIT $4 OFFSET $5",
        )
        .bind(scope.owner)
        .bind(scope.project)
        .bind(scope.task)
        .bind(i64::from(page.limit))
        .bind(i64::from(page.offset))
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        let items = rows
            .into_iter()
            .map(|(id, author, body, created_at)| {
                Ok(TaskComment {
                    id,
                    author,
                    body,
                    created_at: Timestamp::from_microsecond(created_at).map_err(|error| {
                        DomainError::internal("database.task.comments.timestamp", error)
                    })?,
                })
            })
            .collect::<DomainResult<_>>()?;
        Ok(PaginatedResult {
            items,
            total: u64::try_from(total)
                .map_err(|error| DomainError::internal("database.task.comments.count", error))?,
        })
    }

    pub(super) async fn insert_comment(
        &self,
        scope: CommentScope,
        comment: &TaskComment,
    ) -> DomainResult<()> {
        let (mut tx, _) = self
            .begin(scope.owner, WorkParent::Project(scope.project))
            .await?;
        Self::require_live_top_level_task(&mut tx, scope.owner, scope.project, scope.task, false)
            .await?;
        sqlx::query(
            "INSERT INTO task_comments (id, owner_id, project_id, task_id, author_id, body, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(comment.id).bind(scope.owner).bind(scope.project).bind(scope.task).bind(comment.author)
        .bind(&comment.body).bind(comment.created_at.as_microsecond())
        .execute(&mut *tx).await.map_err(failed)?;
        let notice = Notice {
            actor: comment.author,
            owner: scope.owner,
            project: scope.project,
            work: scope.task,
            at: comment.created_at,
        };
        let mentioned = notice.mention(&mut tx, &comment.body, "").await?;
        let assigned: Vec<Uuid> = sqlx::query_scalar(
            "SELECT account_id FROM work_assignees
             WHERE owner_id = $1 AND work_id = $2 AND account_id <> ALL($3)",
        )
        .bind(scope.owner)
        .bind(scope.task)
        .bind(mentioned)
        .fetch_all(&mut *tx)
        .await
        .map_err(failed)?;
        notice
            .tell(&mut tx, NotificationKind::Commented, &assigned)
            .await?;
        Self::advance_owner_cursor(&mut tx, scope.owner).await?;
        tx.commit().await.map_err(failed)
    }

    pub(super) async fn remove_comment(
        &self,
        scope: CommentScope,
        actor: Uuid,
        id: Uuid,
    ) -> DomainResult<()> {
        let (mut tx, _) = self
            .begin(scope.owner, WorkParent::Project(scope.project))
            .await?;
        Self::require_live_top_level_task(&mut tx, scope.owner, scope.project, scope.task, false)
            .await?;
        let author = sqlx::query_scalar::<_, Uuid>(
            "SELECT author_id FROM task_comments
             WHERE owner_id = $1 AND project_id = $2 AND task_id = $3 AND id = $4 FOR UPDATE",
        )
        .bind(scope.owner)
        .bind(scope.project)
        .bind(scope.task)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed)?
        .ok_or_else(|| DomainError::not_found("Comment", id.to_string()))?;
        scope.require_removal(actor, author)?;
        let deleted = sqlx::query(
            "DELETE FROM task_comments c
             WHERE c.owner_id = $1 AND c.project_id = $2 AND c.task_id = $3 AND c.id = $4
               AND EXISTS (SELECT 1 FROM project_access a
                 WHERE a.owner_id = c.owner_id AND a.project_id = c.project_id
                   AND a.account_id = $5 AND a.role IN ('owner', 'editor'))",
        )
        .bind(scope.owner)
        .bind(scope.project)
        .bind(scope.task)
        .bind(id)
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if deleted.rows_affected() != 1 {
            return Err(DomainError::forbidden("You can’t edit this project."));
        }
        Self::advance_owner_cursor(&mut tx, scope.owner).await?;
        tx.commit().await.map_err(failed)
    }
}
