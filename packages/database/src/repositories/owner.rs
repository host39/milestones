use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use milestones_core::{DomainError, DomainResult, Role, Shared};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::sharing::current_role;

type Write = Transaction<'static, Postgres>;

const OWNER_LOCK: i32 = i32::from_be_bytes(*b"mown");
const CREDENTIAL_LOCK: i32 = i32::from_be_bytes(*b"mpwd");

/// A separate lock coordinates the app's calls into RSAuth. Other owner transactions
/// cannot wait on it and hold a connection the provider needs to complete its operation.
pub async fn lock_credentials(pool: &PgPool, owner: Uuid) -> DomainResult<Option<Write>> {
    let mut tx = pool.begin().await.map_err(failed)?;
    let acquired = sqlx::query_scalar::<_, bool>(
        "SELECT pg_try_advisory_xact_lock($1, hashtext($2::uuid::text))",
    )
    .bind(CREDENTIAL_LOCK)
    .bind(owner)
    .fetch_one(&mut *tx)
    .await
    .map_err(failed)?;
    Ok(acquired.then_some(tx))
}

/// The provider checks the original credential again after the body arrives.
#[async_trait]
pub trait WriteSession: Send + Sync {
    async fn identity(&self) -> DomainResult<(Uuid, String)>;
}

struct Request {
    actor: Uuid,
    target: Option<Shared>,
    session: Box<dyn WriteSession>,
}

tokio::task_local! {
    static REQUEST: Arc<Request>;
    static MCP_WRITE: (Uuid, Uuid);
}

/// A hosted tool is authorized by its exact connection and write-scoped token.
pub async fn with_mcp_write<T>(owner: Uuid, token: Uuid, run: impl Future<Output = T>) -> T {
    MCP_WRITE.scope((owner, token), run).await
}

async fn lock_mcp_write(tx: &mut Write, owner: Uuid, token: Uuid) -> DomainResult<()> {
    sqlx::query(
        "SELECT c.token_id FROM mcp_connections c
         JOIN mcp_settings s USING (owner_id)
         JOIN auth.access_tokens t ON t.id=c.token_id AND t.user_id=c.owner_id
         JOIN auth.users u ON u.id=c.owner_id
         WHERE c.owner_id=$1 AND c.token_id=$2 AND NOT c.disconnected AND s.enabled
           AND c.expires_at > now() AND t.expires_at > now() AND 'write' = ANY(t.scopes)
           AND u.pending_since IS NULL AND u.disabled_at IS NULL
           AND (u.access_ended_at IS NULL OR t.created_at > u.access_ended_at)
         FOR SHARE OF c,s,t,u",
    )
    .bind(owner)
    .bind(token)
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
    target: Option<Shared>,
    session: impl WriteSession + 'static,
    handler: impl Future<Output = T>,
) -> T {
    let request = Request {
        actor,
        target,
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

/// Each hierarchy transaction takes the owner lock before graph, attachment and row locks.
/// Shared edits must serialize with changes to memberships and moves between goals.
pub(super) trait OwnerWrite {
    async fn begin_write(&self, owner: Uuid) -> DomainResult<Write>;
    async fn begin_exclusive_write(&self, owner: Uuid) -> DomainResult<Write>;
    async fn begin_removal(&self, owner: Uuid, member: Uuid) -> DomainResult<Write>;
    async fn begin_session_write(&self) -> DomainResult<Write>;
}

/// A pending invitation touches both accounts. Take shared owner locks in key order before
/// updating it so either account's exclusive conversion or audience change can run first.
pub(super) async fn lock_invitation_accounts(
    tx: &mut Write,
    recipient: Uuid,
    sender: Uuid,
) -> DomainResult<()> {
    let keys = sqlx::query_scalar::<_, i32>(
        "SELECT DISTINCT hashtext(account::text) AS key
         FROM unnest(ARRAY[$1::uuid, $2::uuid]) AS accounts(account) ORDER BY key",
    )
    .bind(recipient)
    .bind(sender)
    .fetch_all(&mut **tx)
    .await
    .map_err(failed)?;
    for key in keys {
        sqlx::query("SELECT pg_advisory_xact_lock_shared($1, $2)")
            .bind(OWNER_LOCK)
            .bind(key)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
    }
    Ok(())
}

impl OwnerWrite for PgPool {
    async fn begin_write(&self, owner: Uuid) -> DomainResult<Write> {
        begin(self, Some(owner), false, None).await
    }

    async fn begin_exclusive_write(&self, owner: Uuid) -> DomainResult<Write> {
        begin(self, Some(owner), true, None).await
    }

    async fn begin_removal(&self, owner: Uuid, member: Uuid) -> DomainResult<Write> {
        begin(self, Some(owner), false, Some(member)).await
    }

    // Sealed spaces have their own permissions and locking order.
    async fn begin_session_write(&self) -> DomainResult<Write> {
        begin(self, None, false, None).await
    }
}

async fn begin(
    pool: &PgPool,
    owner: Option<Uuid>,
    exclusive: bool,
    removal: Option<Uuid>,
) -> DomainResult<Write> {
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
    if let Ok((actor, token)) = MCP_WRITE.try_with(|pair| *pair) {
        if owner.is_some_and(|owner| owner != actor) {
            return Err(DomainError::forbidden(
                "This connection can change only its own records.",
            ));
        }
        lock_mcp_write(&mut tx, actor, token).await?;
    }
    if let Some(owner) = owner {
        let shared = request
            .as_ref()
            .is_some_and(|request| request.actor != owner);
        let lock = if exclusive || shared {
            "SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))"
        } else {
            "SELECT pg_advisory_xact_lock_shared($1, hashtext($2::uuid::text))"
        };
        sqlx::query(lock)
            .bind(OWNER_LOCK)
            .bind(owner)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
    }
    if let Some((request, (session, username))) = identity {
        lock_session(&mut tx, request.actor, session, &username).await?;
        if let Some(owner) = owner
            && owner != request.actor
        {
            let denied = || DomainError::forbidden("You can no longer make this change.");
            let target = request.target.ok_or_else(denied)?;
            let access = current_role(&mut *tx, request.actor, target).await?;
            let minimum = if removal == Some(request.actor) {
                Role::Viewer
            } else {
                Role::Editor
            };
            if !access.is_some_and(|(current, role)| current == owner && role >= minimum) {
                return Err(denied());
            }
        }
    }
    Ok(tx)
}
