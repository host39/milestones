use jiff::Timestamp;
use milestones_core::{
    CommentAccess, CommentScope, DomainError, DomainResult, PaginatedResult, PaginationOptions,
    TaskComment, WorkParent,
};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::projects::sharing::{shared_task_reader, shared_writer};
use crate::repositories::work::PgWorkRepository;

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.task.comments.failed", error)
}

fn missing(scope: CommentScope) -> DomainError {
    DomainError::not_found("Task", scope.task.to_string())
}

async fn require_task(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    scope: CommentScope,
    allow_archived: bool,
) -> DomainResult<()> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT w.id FROM work_items w
         JOIN records r ON r.owner_id = w.owner_id AND r.id = w.id AND r.kind = w.kind
         JOIN projects p ON p.owner_id = w.owner_id AND p.id = w.project_id
         JOIN records pr ON pr.owner_id = p.owner_id AND pr.id = p.id AND pr.kind = p.kind
         WHERE w.owner_id = $1 AND w.project_id = $2 AND w.id = $3
           AND w.kind = 'task' AND w.parent_id IS NULL AND r.deleted_at IS NULL
           AND pr.deleted_at IS NULL AND ($4 OR NOT p.archived)",
    )
    .bind(owner)
    .bind(scope.project)
    .bind(scope.task)
    .bind(allow_archived)
    .fetch_optional(&mut **tx)
    .await
    .map_err(failed)?
    .ok_or_else(|| missing(scope))?;
    Ok(())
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
        require_task(
            &mut tx,
            owner,
            scope,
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
        require_task(&mut tx, owner, scope, false).await?;
        sqlx::query(
            "INSERT INTO task_comments (id, owner_id, project_id, task_id, author_id, body, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(comment.id).bind(owner).bind(scope.project).bind(scope.task).bind(scope.actor)
        .bind(&comment.body).bind(comment.created_at.as_microsecond())
        .execute(&mut *tx).await.map_err(failed)?;
        // A replace preview made before this comment must not erase the new thread entry.
        sqlx::query(
            "INSERT INTO owner_changes (owner_id, revision) VALUES ($1, 1)
             ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }
}
