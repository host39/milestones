use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use milestones_core::domains::mcp::McpGrant;
use milestones_core::{DomainError, DomainResult};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

type Write = Transaction<'static, Postgres>;

/// The provider checks the original credential again after the body arrives.
#[async_trait]
pub trait WriteSession: Send + Sync {
    async fn identity(&self) -> DomainResult<(Uuid, String)>;
}

struct Request {
    actor: Uuid,
    session: Box<dyn WriteSession>,
}

tokio::task_local! {
    static REQUEST: Arc<Request>;
    static MCP_WRITE: (Uuid, Uuid, Arc<McpGrant>);
}

/// A hosted tool is authorized by its exact connection and write-scoped token.
pub async fn with_mcp_write<T>(
    owner: Uuid,
    token: Uuid,
    consent: Arc<McpGrant>,
    run: impl Future<Output = T>,
) -> T {
    MCP_WRITE.scope((owner, token, consent), run).await
}

async fn lock_mcp_write(
    tx: &mut Write,
    owner: Uuid,
    token: Uuid,
    consent: &McpGrant,
) -> DomainResult<()> {
    // Settings pause existing connections. Project and deletion consent belongs to
    // the connection itself, before the engine filters out private projects.
    let projects = (!consent.every_project).then_some(&consent.projects);
    sqlx::query(
        "WITH locked AS (
            SELECT c.expires_at FROM mcp_settings s
            JOIN mcp_connections c USING (owner_id)
            WHERE c.owner_id=$1 AND c.token_id=$2 AND NOT c.disconnected AND s.enabled
              AND c.project_ids IS NOT DISTINCT FROM $3::uuid[] AND c.allow_destructive=$4
            FOR SHARE OF s,c
         )
         SELECT expires_at FROM locked WHERE expires_at > clock_timestamp()",
    )
    .bind(owner)
    .bind(token)
    .bind(projects)
    .bind(consent.allow_destructive)
    .fetch_optional(&mut **tx)
    .await
    .map_err(failed)?
    .ok_or_else(signed_out)?;
    Ok(())
}

/// Scope the HTTP actor to the handler's future. Background jobs and repository tests have
/// no browser or API session. Child tasks do not inherit this scope.
pub async fn with_write_session<T>(
    actor: Uuid,
    session: impl WriteSession + 'static,
    handler: impl Future<Output = T>,
) -> T {
    let request = Request {
        actor,
        session: Box::new(session),
    };
    REQUEST.scope(Arc::new(request), handler).await
}

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.owner.write.failed", error)
}

fn signed_out() -> DomainError {
    DomainError::new("Sign in again.", "UNAUTHORIZED")
}

async fn lock_session(
    tx: &mut Write,
    actor: Uuid,
    session: Uuid,
    username: &str,
) -> DomainResult<()> {
    // The FK checks the first write of a session. On later writes lock our row against
    // ON DELETE CASCADE until this transaction commits, including after a lock wait.
    sqlx::query("INSERT INTO write_sessions (session_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(session)
        .execute(&mut **tx)
        .await
        .map_err(|error| {
            if error
                .as_database_error()
                .is_some_and(|db| db.is_foreign_key_violation())
            {
                signed_out()
            } else {
                failed(error)
            }
        })?;
    sqlx::query(
        "SELECT session_id FROM write_sessions WHERE session_id = $1
         AND EXISTS (SELECT FROM auth.accounts_named(ARRAY[$2::text]) WHERE id = $3 AND is_active)
         FOR KEY SHARE",
    )
    .bind(session)
    .bind(username)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(failed)?
    .ok_or_else(signed_out)?;
    Ok(())
}

/// Keep the session alive until the ciphertext write commits. Sealed scopes check their
/// membership and lock the affected owner and space rows in their own transaction.
pub(super) trait OwnerWrite {
    async fn begin_write(&self, owner: Uuid) -> DomainResult<Write>;
    async fn begin_session_write(&self) -> DomainResult<Write>;
}

impl OwnerWrite for PgPool {
    async fn begin_write(&self, owner: Uuid) -> DomainResult<Write> {
        begin(self, Some(owner)).await
    }

    async fn begin_session_write(&self) -> DomainResult<Write> {
        begin(self, None).await
    }
}

async fn begin(pool: &PgPool, owner: Option<Uuid>) -> DomainResult<Write> {
    let request = REQUEST.try_with(Arc::clone).ok();
    // RSAuth uses the same pool. Never wait for a second connection while holding one.
    let identity = match &request {
        Some(request) => Some((request, request.session.identity().await?)),
        None => None,
    };
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
        .await
        .map_err(failed)?;
    if let Ok((actor, token, consent)) = MCP_WRITE.try_with(Clone::clone) {
        if owner.is_some_and(|owner| owner != actor) {
            return Err(DomainError::forbidden(
                "This connection can change only its own records.",
            ));
        }
        lock_mcp_write(&mut tx, actor, token, &consent).await?;
    }
    if let Some((request, (session, username))) = identity {
        if owner.is_some_and(|owner| owner != request.actor) {
            return Err(DomainError::forbidden(
                "You can only change your own account.",
            ));
        }
        lock_session(&mut tx, request.actor, session, &username).await?;
    }
    Ok(tx)
}
