use jiff::Timestamp;
use milestones_core::{
    CommentAccess, CommentScope, DomainError, DomainResult, PaginatedResult, PaginationOptions,
    TaskComment, WorkParent,
};
use uuid::Uuid;

use crate::repositories::projects::sharing::{shared_task_reader, shared_writer};
use crate::repositories::work::PgWorkRepository;

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.task.comments.failed", error)
}

fn missing(scope: CommentScope) -> DomainError {
    DomainError::not_found("Task", scope.task.to_string())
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
        let owner = match scope.access {
            CommentAccess::Owner => scope.actor,
            CommentAccess::Shared => shared_task_reader(scope.actor, scope.project)
                .build_query_scalar::<Uuid>()
                .fetch_optional(&mut *tx)
                .await
                .map_err(failed)?
                .ok_or_else(|| missing(scope))?,
        };
        Self::require_live_top_level_task(
            &mut tx,
            owner,
            scope.project,
            scope.task,
            matches!(scope.access, CommentAccess::Owner),
        )
        .await?;
        let total = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM task_comments WHERE owner_id = $1 AND project_id = $2 AND task_id = $3",
        )
        .bind(owner).bind(scope.project).bind(scope.task)
        .fetch_one(&mut *tx).await.map_err(failed)?;
        let rows = sqlx::query_as::<_, (Uuid, Uuid, String, i64)>(
            "SELECT id, author_id, body, created_at FROM task_comments
             WHERE owner_id = $1 AND project_id = $2 AND task_id = $3
             ORDER BY created_at DESC, id DESC LIMIT $4 OFFSET $5",
        )
        .bind(owner)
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
        let owner = match scope.access {
            CommentAccess::Owner => scope.actor,
            CommentAccess::Shared => shared_writer(scope.actor, scope.project)
                .build_query_scalar::<Uuid>()
                .fetch_optional(&self.pool)
                .await
                .map_err(failed)?
                .ok_or_else(|| missing(scope))?,
        };
        let parent = WorkParent::Project(scope.project);
        let (mut tx, _) = self.begin(owner, parent).await?;
        // Revocation and archiving serialize on the same live project row.
        if matches!(scope.access, CommentAccess::Shared)
            && shared_writer(scope.actor, scope.project)
                .build_query_scalar::<Uuid>()
                .fetch_optional(&mut *tx)
                .await
                .map_err(failed)?
                != Some(owner)
        {
            return Err(missing(scope));
        }
        Self::require_live_top_level_task(&mut tx, owner, scope.project, scope.task, false).await?;
        sqlx::query(
            "INSERT INTO task_comments (id, owner_id, project_id, task_id, author_id, body, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(comment.id).bind(owner).bind(scope.project).bind(scope.task).bind(scope.actor)
        .bind(&comment.body).bind(comment.created_at.as_microsecond())
        .execute(&mut *tx).await.map_err(failed)?;
        Self::advance_owner_cursor(&mut tx, owner).await?;
        tx.commit().await.map_err(failed)
    }
}
