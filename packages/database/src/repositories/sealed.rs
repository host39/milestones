//! Encrypted records in their spaces. What an account may do is decided in `SealedService`.

use async_trait::async_trait;
use milestones_core::domains::sealed::{
    BackupAudit, BackupReplacement, BackupTransfer, ObservedAccount, Sealed, SealedChange,
    SealedFile, SealedRecord, SealedRepository, Space, SpaceInvitation, SpaceMember, SpacePosition,
    SpaceRecords, SpaceScope, backup_conflict, history_changed,
};
use milestones_core::domains::sharing::limit::MAX_PENDING;
use milestones_core::domains::taskies::TaskiesFeed;
use milestones_core::{DomainError, DomainResult, NewMember, Role};
use rsauth::{AuthError, GroupId, Refusal, RsAuth, Sealer, admit};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::attachments::{exceeded, lock_file, release};
use crate::repositories::audit;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::sealed::invitations::{invitation_place, reserve_invitation};

mod access;
pub use access::{KeyWriteGuard, KeyWrites};
mod cleanup;
mod invitations;
#[cfg(test)]
#[path = "../../tests/sealed/pages.rs"]
mod pages;
mod publish;
mod quota;
mod replacement;
mod sharing;

pub use sharing::SharingWrite;
mod taskies;

pub use cleanup::PgVaultCleanup;
pub use invitations::INVITATION_HANDLE_FIELD;
pub use taskies::with_taskies_edit;

pub(super) const IS_ENCRYPTED: &str =
    "SELECT EXISTS (SELECT FROM sealed_accounts WHERE owner_id = $1)";

// Someone in both a project and its goal has the higher of the two roles.
const SPACES: &str = "SELECT DISTINCT ON (s.id) s.seq, s.id, s.owner_id, s.record_id, s.goal_id,
       s.kind, a.role, s.history, s.previous_history, s.restore_seq
     FROM sealed_access a JOIN sealed_spaces s ON s.id = a.space_id
     WHERE a.account_id = $1
     ORDER BY s.id, array_position(ARRAY['owner', 'editor', 'viewer'], a.role)";

// Who joined the goal of a shared project is in the project too.
const MEMBERS: &str = "SELECT s.id, m.account_id, m.role,
       CASE WHEN m.accepted_at IS NULL THEN m.invited_as END AS invited_as,
       m.space_id <> s.id AS inherited
     FROM sealed_spaces s
     LEFT JOIN sealed_spaces g ON g.owner_id = s.owner_id AND g.record_id = s.goal_id
     JOIN sealed_members m ON m.space_id = s.id
       OR (m.space_id = g.id AND m.accepted_at IS NOT NULL)
     WHERE s.id = ANY($1) ORDER BY inherited, m.created_at, m.account_id";

const VISIBLE_NAMES: &str = "SELECT DISTINCT candidate.id FROM unnest($2::uuid[]) AS candidate(id)
     WHERE candidate.id = $1 OR EXISTS (
       SELECT FROM sealed_access mine JOIN sealed_access other USING (space_id)
       WHERE mine.account_id = $1 AND other.account_id = candidate.id
     )";

const INVITATIONS: &str = "SELECT s.seq, s.id, s.owner_id, s.record_id, s.goal_id, s.kind, m.role,
       m.title_kid, m.sealed_title, s.history, s.previous_history, s.restore_seq
     FROM sealed_members m JOIN sealed_spaces s ON s.id = m.space_id
     WHERE m.account_id = $1 AND m.accepted_at IS NULL ORDER BY m.created_at, s.id LIMIT $2";

const PAGE_BYTES: i64 = 4 * 1024 * 1024;
// octet_length reads the size from the TOAST pointer without loading the payload.
const RECORDS: &str = "SELECT space_id, version, seq, id, file_id, kind, kid, sealed, removed
FROM (
    SELECT candidates.*,
        SUM(octet_length(kid) + octet_length(sealed)) OVER (ORDER BY place, seq) AS used
    FROM (
        SELECT asked.place, r.*
        FROM unnest($1::uuid[], $2::bigint[]) WITH ORDINALITY AS asked (space_id, after, place)
        CROSS JOIN LATERAL (
            SELECT space_id, version, seq, id, file_id, kind, kid, sealed, removed
            FROM sealed_records WHERE space_id = asked.space_id AND seq > asked.after
            ORDER BY seq LIMIT $3
        ) AS r
        ORDER BY asked.place, r.seq LIMIT $3
    ) AS candidates
) AS page
WHERE used <= $4 ORDER BY place, seq";

const LOCK_SPACES: &str = "SELECT id FROM sealed_spaces WHERE id = ANY($1) ORDER BY id FOR UPDATE";

const PARENT_SPACES: &str =
    "SELECT child.id, goal.id FROM sealed_spaces child JOIN sealed_spaces goal
       ON goal.owner_id = child.owner_id AND goal.record_id = child.goal_id AND goal.kind = 'goal'
     WHERE child.id = ANY($1) ORDER BY child.id";

fn refused(refusal: Refusal) -> DomainError {
    DomainError::business_rule(refusal.to_string(), refusal.code())
}

fn group_check_failed(error: AuthError) -> DomainError {
    match error {
        AuthError::SharingConflict => refused(Refusal::OtherKey),
        error => DomainError::internal("database.sealed.groups.failed", error),
    }
}

macro_rules! changes {
    () => {
        "unnest($1::uuid[], $2::text[], $3::uuid[], $4::bigint[], $5::text[], $6::text[],
           $7::uuid[], $8::boolean[]) WITH ORDINALITY
         AS c(space_id, kind, id, version, kid, sealed, file_id, removed, position)"
    };
}

const STALE: &str = concat!(
    "SELECT EXISTS (SELECT FROM ",
    changes!(),
    " LEFT JOIN sealed_records r ON r.space_id = c.space_id AND r.kind = c.kind AND r.id = c.id
     WHERE c.version <> COALESCE(r.version, 0) + 1)"
);

const UNKNOWN_FILE: &str = concat!(
    "SELECT EXISTS (SELECT FROM ",
    changes!(),
    " JOIN sealed_spaces s ON s.id = c.space_id
     LEFT JOIN sealed_files f ON f.id = c.file_id AND f.owner_id = s.owner_id
     WHERE c.file_id IS NOT NULL AND f.id IS NULL)"
);

// Each record gets its own position, so a page can end anywhere.
const WRITE: &str = concat!(
    "INSERT INTO sealed_records (version, seq, space_id, id, file_id, kind, kid, sealed, removed)
     SELECT c.version, s.seq + row_number() OVER (PARTITION BY c.space_id ORDER BY c.position),
       c.space_id, c.id, c.file_id, c.kind, c.kid, c.sealed, c.removed
     FROM ",
    changes!(),
    " JOIN sealed_spaces s ON s.id = c.space_id
     ON CONFLICT (space_id, kind, id) DO UPDATE SET version = excluded.version, seq = excluded.seq,
       file_id = excluded.file_id, kid = excluded.kid, sealed = excluded.sealed,
       removed = excluded.removed, feed_position = excluded.feed_position"
);

const DISPLACED_FILES: &str =
    "SELECT DISTINCT r.file_id FROM unnest($1::uuid[], $2::text[], $3::uuid[], $4::uuid[])
         AS c(space_id, kind, id, file_id)
     JOIN sealed_records r ON (r.space_id,r.kind,r.id)=(c.space_id,c.kind,c.id)
     WHERE c.kind='attachment' AND r.file_id IS NOT NULL AND r.file_id IS DISTINCT FROM c.file_id";

const RETIRE_DISPLACED: &str = "DELETE FROM sealed_files f WHERE f.id=ANY($1)
     AND NOT EXISTS (SELECT FROM sealed_records r WHERE r.file_id=f.id)";

const ADVANCE: &str = "UPDATE sealed_spaces s SET seq = s.seq + c.count
     FROM (SELECT space_id, count(*) FROM unnest($1::uuid[]) AS space_id GROUP BY space_id) c
     WHERE s.id = c.space_id
     RETURNING s.id, s.history, s.seq";

// Everyone in a space follows its owner's cursor.
const NOTIFY: &str = "INSERT INTO owner_changes (owner_id, revision)
     SELECT DISTINCT owner_id, 1 FROM sealed_spaces WHERE id = ANY($1) ORDER BY owner_id
     ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1";

const NOTIFY_OWNER: &str = "INSERT INTO owner_changes (owner_id, revision) VALUES ($1, 1)
     ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1";

// Take the same ordered locks as a push. A member must share the space lock with
// its owner so a role check remains valid through file registration.
const SHARING_HISTORIES: &str = "SELECT s.id, s.history FROM sealed_spaces s
    WHERE (s.id = $1 AND s.owner_id = $1 AND s.kind = 'account')
       OR (s.id = $2 AND (s.owner_id = $1 OR EXISTS (
           SELECT FROM sealed_members m WHERE m.space_id = s.id AND m.account_id = $1
       )))
    ORDER BY s.id FOR UPDATE OF s";

const SAVE_SPACE: &str = "INSERT INTO sealed_spaces (id, owner_id, record_id, goal_id, kind)
     VALUES ($1, $2, $3, $4, $5)
     ON CONFLICT DO NOTHING RETURNING history";

const MOVE_SPACE: &str = "UPDATE sealed_spaces SET goal_id = $4
     WHERE id = $1 AND owner_id = $2 AND record_id = $3 AND kind = $5 RETURNING history";

const DELETE_SPACE: &str = "DELETE FROM sealed_spaces s WHERE s.id = $1 AND s.owner_id = $2
     AND s.kind <> 'account' AND NOT EXISTS (
       SELECT FROM sealed_records r WHERE r.space_id = s.id AND NOT r.removed)";

const INVITE: &str =
    "INSERT INTO sealed_members (space_id, account_id, role, invited_as, title_kid, sealed_title)
     SELECT id, $2, $3, $4, $5, $6 FROM sealed_spaces
     WHERE id = $1 AND owner_id = $7 AND kind <> 'account'
     ON CONFLICT DO NOTHING";

const SET_ROLE: &str =
    "UPDATE sealed_members SET role = $3 WHERE space_id = $1 AND account_id = $2";

const REMOVE: &str = "DELETE FROM sealed_members WHERE space_id = $1 AND account_id = $2";

const ACCEPT: &str = "UPDATE sealed_members m SET accepted_at = now(), invited_as = NULL, title_kid = NULL, sealed_title = NULL FROM sealed_spaces s
     WHERE m.space_id = $1 AND m.account_id = $2 AND m.accepted_at IS NULL AND s.id = m.space_id
     RETURNING s.owner_id";

const DECLINE: &str = "DELETE FROM sealed_members m USING sealed_spaces s
     WHERE m.space_id = $1 AND m.account_id = $2 AND m.accepted_at IS NULL AND s.id = m.space_id
     RETURNING s.owner_id";

const STORED: &str = "SELECT (COALESCE(SUM(byte_size), 0) +
        COALESCE((SELECT SUM(byte_size) FROM attachment_uploads
            WHERE owner_id=$1), 0))::bigint
     FROM sealed_files WHERE owner_id = $1";

const ADD_FILE: &str = "INSERT INTO sealed_files (id, owner_id, byte_size) VALUES ($1, $2, $3)";

const FILE: &str = "SELECT f.owner_id, f.byte_size FROM sealed_files f WHERE f.id = $2 AND EXISTS (
       SELECT FROM sealed_records r JOIN sealed_access a ON a.space_id = r.space_id
       WHERE r.file_id = f.id AND a.account_id = $1)";

const BACKUP_COLLISIONS: &str = "SELECT id FROM record_reservations
    WHERE owner_id <> $1 AND id = ANY($2) ORDER BY id";

const LOCK_BACKUP_IDENTITIES: &str = "SELECT id FROM record_reservations
    WHERE (owner_id <> $1 AND id = ANY($2)) OR id = ANY($3) ORDER BY id FOR SHARE";

const RETIRE_FILES: &str =
    "DELETE FROM sealed_files f WHERE f.created_at < now() - interval '1 day'
    AND NOT EXISTS (SELECT FROM sealed_records r WHERE r.file_id = f.id)";

async fn lock_backup_identities(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
    transfer: &BackupTransfer,
) -> DomainResult<()> {
    let reserved: Vec<Uuid> = sqlx::query_scalar(LOCK_BACKUP_IDENTITIES)
        .bind(account)
        .bind(&transfer.sources)
        .bind(&transfer.destinations)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?;
    if reserved != transfer.sources {
        return Err(backup_conflict());
    }
    Ok(())
}

fn failed(error: sqlx::Error) -> DomainError {
    if let Some(db) = error.as_database_error() {
        if db.constraint() == Some("record_reservations_id") {
            return id_reserved();
        }
        if db
            .code()
            .is_some_and(|code| matches!(code.as_ref(), "40P01" | "40001"))
        {
            return milestones_core::domains::sealed::conflict();
        }
    }
    DomainError::internal("database.sealed.failed", error)
}

fn id_reserved() -> DomainError {
    DomainError::business_rule(
        "A record ID is already in use. No planning records were changed.",
        "RECORD_ID_RESERVED",
    )
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.sealed.row.invalid", error)
}

#[derive(sqlx::FromRow)]
struct SpaceRow {
    seq: i64,
    restore_seq: i64,
    history: Uuid,
    previous_history: Option<Uuid>,
    id: Uuid,
    owner_id: Uuid,
    record_id: Option<Uuid>,
    goal_id: Option<Uuid>,
    kind: String,
    role: String,
}

#[derive(sqlx::FromRow)]
struct InvitationRow {
    #[sqlx(flatten)]
    space: SpaceRow,
    title_kid: Option<String>,
    sealed_title: Option<String>,
}

impl TryFrom<SpaceRow> for Space {
    type Error = DomainError;

    fn try_from(row: SpaceRow) -> DomainResult<Self> {
        let scope = match (row.kind.as_str(), row.record_id) {
            ("account", None) => SpaceScope::Account,
            ("goal", Some(id)) => SpaceScope::Goal(id),
            ("project", Some(id)) => SpaceScope::Project {
                id,
                goal: row.goal_id,
            },
            _ => return Err(invalid(row.kind)),
        };
        Ok(Self {
            id: row.id,
            owner: row.owner_id,
            history: row.history,
            previous_history: row.previous_history,
            restore_seq: row.restore_seq,
            scope,
            role: row.role.parse::<Role>().map_err(invalid)?,
            seq: row.seq,
        })
    }
}

fn columns(scope: SpaceScope) -> (Option<Uuid>, Option<Uuid>, &'static str) {
    match scope {
        SpaceScope::Account => (None, None, "account"),
        SpaceScope::Goal(id) => (Some(id), None, "goal"),
        SpaceScope::Project { id, goal } => (Some(id), goal, "project"),
    }
}

#[derive(sqlx::FromRow)]
struct RecordRow {
    space_id: Uuid,
    version: i64,
    seq: i64,
    id: Uuid,
    file_id: Option<Uuid>,
    kind: String,
    kid: String,
    sealed: String,
    removed: bool,
}

impl TryFrom<RecordRow> for SealedRecord {
    type Error = DomainError;

    fn try_from(row: RecordRow) -> DomainResult<Self> {
        Ok(Self {
            kind: row.kind.parse().map_err(|kind: String| invalid(kind))?,
            id: row.id,
            version: row.version,
            seq: row.seq,
            content: Sealed {
                kid: row.kid,
                data: row.sealed,
            },
            removed: row.removed,
            file: row.file_id,
        })
    }
}

/// The changes as one array for each column.
#[derive(Default)]
struct Columns<'a> {
    spaces: Vec<Uuid>,
    kinds: Vec<&'static str>,
    ids: Vec<Uuid>,
    versions: Vec<i64>,
    kids: Vec<&'a str>,
    sealed: Vec<&'a str>,
    files: Vec<Option<Uuid>>,
    removed: Vec<bool>,
}

impl<'a> FromIterator<&'a SealedChange> for Columns<'a> {
    fn from_iter<T: IntoIterator<Item = &'a SealedChange>>(changes: T) -> Self {
        let mut columns = Self::default();
        for change in changes {
            columns.removed.push(change.removed);
            columns.spaces.push(change.space);
            columns.kinds.push(change.kind.as_str());
            columns.ids.push(change.id);
            columns.versions.push(change.version);
            columns.kids.push(&change.content.kid);
            columns.sealed.push(&change.content.data);
            columns.files.push(change.file);
        }
        columns
    }
}

macro_rules! bind {
    ($query:expr, $columns:expr) => {
        $query
            .bind(&$columns.spaces)
            .bind(&$columns.kinds)
            .bind(&$columns.ids)
            .bind(&$columns.versions)
            .bind(&$columns.kids)
            .bind(&$columns.sealed)
            .bind(&$columns.files)
            .bind(&$columns.removed)
    };
}

/// The caller holds the owner locks and the lock of every space.
/// Returns the new positions, or `None` when a version has moved on.
async fn write(
    tx: &mut Transaction<'_, Postgres>,
    columns: &Columns<'_>,
    limit: Option<u64>,
) -> DomainResult<Option<Vec<SpacePosition>>> {
    if bind!(sqlx::query_scalar::<_, bool>(STALE), columns)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?
    {
        return Ok(None);
    }
    if bind!(sqlx::query_scalar::<_, bool>(UNKNOWN_FILE), columns)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?
    {
        return Err(DomainError::business_rule(
            "Upload the file again.",
            "FILE_MISSING",
        ));
    }
    if let Some(limit) = limit {
        quota::changes(tx, columns, limit).await?;
    }
    let displaced = if columns.kinds.contains(&"attachment") {
        sqlx::query_scalar::<_, Uuid>(DISPLACED_FILES)
            .bind(&columns.spaces)
            .bind(&columns.kinds)
            .bind(&columns.ids)
            .bind(&columns.files)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?
    } else {
        Vec::new()
    };
    bind!(sqlx::query(WRITE), columns)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    if !displaced.is_empty() {
        // Files uploaded for another request remain staged, and moving or sharing an
        // attachment can leave a live reference in another space.
        sqlx::query(RETIRE_DISPLACED)
            .bind(&displaced)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
    }
    let positions = sqlx::query_as(ADVANCE)
        .bind(&columns.spaces)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?
        .into_iter()
        .map(|(id, history, seq)| SpacePosition { id, history, seq })
        .collect();
    sqlx::query(NOTIFY)
        .bind(&columns.spaces)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    Ok(Some(positions))
}

async fn notify(tx: &mut Transaction<'_, Postgres>, owner: Uuid) -> DomainResult<()> {
    sqlx::query(NOTIFY_OWNER)
        .bind(owner)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    Ok(())
}

#[derive(Clone)]
pub struct PgSealedRepository {
    pool: PgPool,
    auth: RsAuth,
    sealer: Sealer,
    owner_max_bytes: Option<u64>,
    sealed_max_bytes: u64,
}

impl PgSealedRepository {
    pub fn new(
        pool: PgPool,
        auth: RsAuth,
        sealer: Sealer,
        owner_max_bytes: Option<u64>,
        sealed_max_bytes: u64,
    ) -> Self {
        Self {
            pool,
            auth,
            sealer,
            owner_max_bytes,
            sealed_max_bytes,
        }
    }

    async fn check_group_keys(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        groups: &[GroupId],
        parents: &[(Uuid, Uuid)],
        changes: &[SealedChange],
    ) -> DomainResult<()> {
        if groups.is_empty() {
            return Ok(());
        }
        let mut all = groups.to_vec();
        all.extend(parents.iter().map(|(_, parent)| GroupId::from(*parent)));
        let mut sharing = self.auth.sharing_on(tx);
        sharing.lock(&all).await.map_err(group_check_failed)?;
        let places = sharing
            .memberships(account.into(), groups)
            .await
            .map_err(group_check_failed)?;
        for group in groups {
            let place = places
                .iter()
                .find(|place| place.group == *group)
                .ok_or_else(|| refused(Refusal::OtherKey))?;
            if let Some(parent) = place.through
                && !parents.contains(&(group.as_uuid(), parent.as_uuid()))
            {
                return Err(refused(Refusal::OtherKey));
            }
            let status = place.status();
            for change in changes
                .iter()
                .filter(|change| change.space == group.as_uuid())
            {
                admit(Some(&status), Some(&change.content.kid)).map_err(refused)?;
            }
        }
        Ok(())
    }

    /// The hosted engine loads every space the account owns, including removed records.
    /// Count envelopes in PostgreSQL so the ciphertext never has to leave the database.
    pub async fn snapshot_exceeds(&self, owner: Uuid, limit: usize) -> DomainResult<bool> {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(octet_length(r.kid) + octet_length(r.sealed)), 0) > $2::bigint
             FROM sealed_records r JOIN sealed_spaces s ON s.id = r.space_id
             WHERE s.owner_id = $1",
        )
        .bind(owner)
        .bind(i64::try_from(limit).map_err(invalid)?)
        .fetch_one(&self.pool)
        .await
        .map_err(failed)
    }

    pub async fn taskies_positions(&self, owner: Uuid) -> DomainResult<TaskiesFeed> {
        // Read the space histories and the public feed positions in one database snapshot.
        let rows =
            sqlx::query_as::<_, (Uuid, Uuid, i64, Option<String>, Option<Uuid>, Option<i64>)>(
                "SELECT s.id, s.history, s.seq, r.kind, r.id, r.feed_position
             FROM sealed_spaces s LEFT JOIN sealed_records r ON s.id=r.space_id
                 AND r.kind IN ('project','work','label','label_assignment') AND NOT r.removed
             WHERE s.owner_id=$1 LIMIT 100001",
            )
            .bind(owner)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?;
        if rows.len() > 100_000 {
            return Err(DomainError::business_rule(
                "This account exceeds the server’s linked work limit.",
                "TASKIES_PULL_UNAVAILABLE",
            ));
        }
        let mut feed = TaskiesFeed::default();
        for (space, history, seq, kind, id, position) in rows {
            feed.spaces.insert(space, (history, seq));
            if let (Some(kind), Some(id), Some(position)) = (kind, id, position) {
                feed.records.push((kind, id, position));
            }
        }
        Ok(feed)
    }

    pub async fn due_accounts(&self) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar(
            "SELECT owner_id FROM sealed_accounts
             WHERE next_upkeep_at <= now() ORDER BY next_upkeep_at, owner_id LIMIT 6",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(failed)
    }

    pub async fn schedule_next(&self, account: Uuid, succeeded: bool) -> DomainResult<()> {
        sqlx::query("UPDATE sealed_accounts SET next_upkeep_at = now() +
                    CASE WHEN $2 THEN interval '1 day' ELSE interval '15 minutes' END WHERE owner_id=$1")
            .bind(account).bind(succeeded).execute(&self.pool).await.map_err(failed)?;
        Ok(())
    }

    /// The vault FK makes account initialization atomic with concurrent vault deletion.
    pub async fn initialize_account(&self, owner: Uuid) -> DomainResult<bool> {
        let mut tx = self.pool.begin().await.map_err(failed)?;
        let result = sqlx::query(
            "INSERT INTO sealed_accounts (owner_id) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await;
        if let Err(error) = result {
            if error
                .as_database_error()
                .is_some_and(|db| db.is_foreign_key_violation())
            {
                return Ok(false);
            }
            return Err(failed(error));
        }
        sqlx::query(
            "INSERT INTO sealed_spaces (id, owner_id, kind) VALUES ($1, $1, 'account')
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    /// Compare the device's history inside the write transaction, after body receipt.
    /// Keep the conversion lock and the same ordered row locks as a push.
    async fn begin_observed(
        &self,
        caller: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<Transaction<'static, Postgres>> {
        let mut tx = self.begin_membership_write(caller.id).await?;
        Self::lock_observed(&mut tx, caller, space).await?;
        Ok(tx)
    }

    pub async fn begin_membership_write(
        &self,
        account: Uuid,
    ) -> DomainResult<Transaction<'static, Postgres>> {
        self.pool.begin_write(account).await
    }

    async fn lock_observed(
        tx: &mut Transaction<'_, Postgres>,
        caller: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<()> {
        let current: Vec<(Uuid, Uuid)> = sqlx::query_as(SHARING_HISTORIES)
            .bind(caller.id)
            .bind(space)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?;
        if !current.contains(&(caller.id, caller.history)) {
            return Err(history_changed());
        }
        Ok(())
    }

    /// Runs one statement on a space and moves its owner's cursor when it changed something.
    async fn change_member(
        &self,
        caller: ObservedAccount,
        space: &Space,
        statement: &'static str,
        account: Uuid,
        values: &[&str],
    ) -> DomainResult<bool> {
        let mut tx = self.begin_observed(caller, space.id).await?;
        let mut query = sqlx::query(statement).bind(space.id).bind(account);
        for value in values {
            query = query.bind(*value);
        }
        let changed = query
            .execute(&mut *tx)
            .await
            .map_err(failed)?
            .rows_affected();
        if changed == 0 {
            return Ok(false);
        }
        notify(&mut tx, space.owner).await?;
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn answer(
        &self,
        statement: &'static str,
        account: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<bool> {
        let mut tx = self.begin_membership_write(account.id).await?;
        let answered = Self::answer_on(&mut tx, statement, account, space).await?;
        if answered {
            tx.commit().await.map_err(failed)?;
        }
        Ok(answered)
    }

    async fn answer_on(
        tx: &mut Transaction<'_, Postgres>,
        statement: &'static str,
        account: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<bool> {
        Self::lock_observed(tx, account, space).await?;
        let owner = sqlx::query_scalar::<_, Uuid>(statement)
            .bind(space)
            .bind(account.id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(failed)?;
        let Some(owner) = owner else {
            return Ok(false);
        };
        notify(tx, owner).await?;
        Ok(true)
    }
}

#[async_trait]
impl SealedRepository for PgSealedRepository {
    async fn backup_position(&self, account: Uuid) -> DomainResult<BackupReplacement> {
        replacement::position(&self.pool, account).await
    }

    async fn replace_backup(
        &self,
        account: Uuid,
        replacement: &BackupReplacement,
        changes: &[SealedChange],
        audit: BackupAudit,
    ) -> DomainResult<()> {
        self.replace_snapshot(account, replacement, changes, audit)
            .await
    }

    async fn backup_collisions(&self, account: Uuid, ids: &[Uuid]) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar(BACKUP_COLLISIONS)
            .bind(account)
            .bind(ids)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)
    }

    async fn visible_names(&self, caller: Uuid, accounts: &[Uuid]) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar(VISIBLE_NAMES)
            .bind(caller)
            .bind(accounts)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)
    }

    async fn is_initialized(&self, account: Uuid) -> DomainResult<bool> {
        sqlx::query_scalar(IS_ENCRYPTED)
            .bind(account)
            .fetch_one(&self.pool)
            .await
            .map_err(failed)
    }

    async fn spaces(&self, account: Uuid) -> DomainResult<Vec<Space>> {
        sqlx::query_as::<_, SpaceRow>(SPACES)
            .bind(account)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(Space::try_from)
            .collect()
    }

    async fn members(&self, spaces: &[Uuid]) -> DomainResult<Vec<SpaceMember>> {
        sqlx::query_as::<_, (Uuid, Uuid, String, Option<Vec<u8>>, bool)>(MEMBERS)
            .bind(spaces)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|(space, account, role, invited_as, inherited)| {
                Ok(SpaceMember {
                    space,
                    account,
                    role: role.parse().map_err(|role: String| invalid(role))?,
                    invited_as: invited_as
                        .map(|sealed| {
                            let clear = self
                                .sealer
                                .open(&invitation_place(space, account), &sealed)
                                .map_err(invalid)?;
                            String::from_utf8(clear)
                                .map_err(|_| invalid("Invalid invitation handle"))
                        })
                        .transpose()?,
                    inherited,
                })
            })
            .collect()
    }

    async fn invitations(&self, account: Uuid) -> DomainResult<Vec<SpaceInvitation>> {
        sqlx::query_as::<_, InvitationRow>(INVITATIONS)
            .bind(account)
            .bind(MAX_PENDING)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(|row| {
                let title = row
                    .title_kid
                    .zip(row.sealed_title)
                    .and_then(|(kid, data)| Sealed::new(kid, data).ok());
                Ok(SpaceInvitation {
                    space: row.space.try_into()?,
                    title,
                })
            })
            .collect()
    }

    async fn records(&self, asked: &[(Uuid, i64)], limit: u32) -> DomainResult<SpaceRecords> {
        let (spaces, positions): (Vec<_>, Vec<_>) = asked.iter().copied().unzip();
        let rows = sqlx::query_as::<_, RecordRow>(RECORDS)
            .bind(spaces)
            .bind(positions)
            .bind(i64::from(limit))
            .bind(PAGE_BYTES)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?;
        let mut grouped: SpaceRecords = Vec::new();
        for row in rows {
            let space = row.space_id;
            let record = SealedRecord::try_from(row)?;
            if let Some((_, records)) = grouped.last_mut().filter(|(id, _)| *id == space) {
                records.push(record);
            } else {
                grouped.push((space, vec![record]));
            }
        }
        Ok(grouped)
    }

    async fn push(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
        transfer: Option<&BackupTransfer>,
        archive: Option<BackupAudit>,
    ) -> DomainResult<Option<Vec<SpacePosition>>> {
        let columns: Columns<'_> = changes.iter().collect();
        let mut ids: Vec<Uuid> = spaces.iter().map(|space| space.id).collect();
        let shared: Vec<_> = spaces
            .iter()
            .filter(|space| space.scope != SpaceScope::Account)
            .map(|space| space.id)
            .collect();
        let mut tx = self.pool.begin_session_write().await?;
        let parents: Vec<(Uuid, Uuid)> = if shared.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as(PARENT_SPACES)
                .bind(&shared)
                .fetch_all(&mut *tx)
                .await
                .map_err(failed)?
        };
        let groups: Vec<GroupId> = shared.iter().copied().map(GroupId::from).collect();
        self.check_group_keys(&mut tx, account, &groups, &parents, changes)
            .await?;
        ids.extend(parents.iter().map(|(_, parent)| *parent));
        let owners: Vec<Uuid> = spaces.iter().map(|space| space.owner).collect();
        sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=ANY($1) ORDER BY owner_id FOR UPDATE")
            .bind(&owners)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        sqlx::query(LOCK_SPACES)
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        if !shared.is_empty() {
            let current_parents: Vec<(Uuid, Uuid)> = sqlx::query_as(PARENT_SPACES)
                .bind(&shared)
                .fetch_all(&mut *tx)
                .await
                .map_err(failed)?;
            if current_parents != parents {
                return Ok(None);
            }
        }
        // The checks ran before the lock. Repeat them on what is true now.
        let current = sqlx::query_as::<_, SpaceRow>(SPACES)
            .bind(account)
            .fetch_all(&mut *tx)
            .await
            .map_err(failed)?
            .into_iter()
            .map(Space::try_from)
            .collect::<DomainResult<Vec<_>>>()?;
        for space in spaces {
            let Some(now) = current.iter().find(|now| now.id == space.id) else {
                return Ok(None);
            };
            if now.history != space.history {
                return Err(history_changed());
            }
            // Repeat the shared-task position check while holding the write lock.
            let check_position = space.scope != SpaceScope::Account
                && changes.iter().any(|change| {
                    change.space == space.id && change.kind.requires_position(change.removed)
                });
            if now.owner != space.owner
                || now.scope != space.scope
                || now.role != space.role
                || (check_position && now.seq != space.seq)
            {
                return Ok(None);
            }
        }
        let selected = taskies::selected(account, &current)?;
        if let Some(transfer) = transfer {
            lock_backup_identities(&mut tx, account, transfer).await?;
        }
        let Some(positions) = write(&mut tx, &columns, Some(self.sealed_max_bytes)).await? else {
            return Ok(None);
        };
        if let Some(archive) = archive {
            audit::restore(&mut *tx, &self.sealer, account, archive, "succeeded").await?;
        }
        let position = match selected {
            Some(id) => taskies::position(&mut tx, account, id, changes).await?,
            None => None,
        };
        tx.commit().await.map_err(failed)?;
        if let Some(seq) = position {
            taskies::committed(seq);
        }
        Ok(Some(positions))
    }

    async fn save_space(
        &self,
        owner: ObservedAccount,
        id: Uuid,
        scope: SpaceScope,
    ) -> DomainResult<Option<Uuid>> {
        let (record, goal, kind) = columns(scope);
        let mut tx = self.begin_observed(owner, id).await?;
        for statement in [SAVE_SPACE, MOVE_SPACE] {
            if let Some(history) = sqlx::query_scalar(statement)
                .bind(id)
                .bind(owner.id)
                .bind(record)
                .bind(goal)
                .bind(kind)
                .fetch_optional(&mut *tx)
                .await
                .map_err(failed)?
            {
                notify(&mut tx, owner.id).await?;
                tx.commit().await.map_err(failed)?;
                return Ok(Some(history));
            }
        }
        Ok(None)
    }

    async fn delete_space(&self, owner: ObservedAccount, id: Uuid) -> DomainResult<bool> {
        let mut tx = self.begin_observed(owner, id).await?;
        let deleted = sqlx::query(DELETE_SPACE)
            .bind(id)
            .bind(owner.id)
            .execute(&mut *tx)
            .await
            .map_err(failed)?
            .rows_affected();
        if deleted == 0 {
            return Ok(false);
        }
        notify(&mut tx, owner.id).await?;
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn invite(
        &self,
        owner: ObservedAccount,
        space: &Space,
        member: &NewMember,
        title: Option<&Sealed>,
    ) -> DomainResult<bool> {
        let mut tx = self.begin_observed(owner, space.id).await?;
        reserve_invitation(&mut tx, member.account).await?;
        let handle = self.sealer.seal(
            &invitation_place(space.id, member.account),
            member.invited_as.as_bytes(),
        );
        let changed = sqlx::query(INVITE)
            .bind(space.id)
            .bind(member.account)
            .bind(member.role.as_str())
            .bind(handle)
            .bind(title.map(|title| &title.kid))
            .bind(title.map(|title| &title.data))
            .bind(space.owner)
            .execute(&mut *tx)
            .await
            .map_err(failed)?
            .rows_affected();
        if changed == 0 {
            return Ok(false);
        }
        notify(&mut tx, space.owner).await?;
        tx.commit().await.map_err(failed)?;
        Ok(true)
    }

    async fn set_role(
        &self,
        owner: ObservedAccount,
        space: &Space,
        account: Uuid,
        role: Role,
    ) -> DomainResult<bool> {
        self.change_member(owner, space, SET_ROLE, account, &[role.as_str()])
            .await
    }

    async fn remove_member(
        &self,
        caller: ObservedAccount,
        space: &Space,
        account: Uuid,
    ) -> DomainResult<bool> {
        self.change_member(caller, space, REMOVE, account, &[])
            .await
    }

    async fn accept(&self, account: ObservedAccount, space: Uuid) -> DomainResult<bool> {
        self.answer(ACCEPT, account, space).await
    }

    async fn decline(&self, account: ObservedAccount, space: Uuid) -> DomainResult<bool> {
        self.answer(DECLINE, account, space).await
    }

    async fn add_file(
        &self,
        caller: ObservedAccount,
        space: Uuid,
        id: Uuid,
        file: SealedFile,
    ) -> DomainResult<()> {
        let mut tx = self.begin_observed(caller, space).await?;
        let allowed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM sealed_access
             WHERE account_id=$1 AND space_id=$2 AND owner_id=$3 AND role IN ('editor','owner'))",
        )
        .bind(caller.id)
        .bind(space)
        .bind(file.owner)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if !allowed {
            return Err(DomainError::forbidden(
                "You can no longer upload to this space.",
            ));
        }
        lock_file(&mut tx, id).await?;
        release(&mut tx, file.owner, id).await?;
        if let Some(limit) = self.owner_max_bytes {
            let stored: i64 = sqlx::query_scalar(STORED)
                .bind(file.owner)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?;
            if u64::try_from(stored.saturating_add(file.size)).map_err(invalid)? > limit {
                return Err(exceeded());
            }
        }
        sqlx::query(ADD_FILE)
            .bind(id)
            .bind(file.owner)
            .bind(file.size)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)
    }

    async fn file(&self, account: Uuid, id: Uuid) -> DomainResult<Option<SealedFile>> {
        let row = sqlx::query_as::<_, (Uuid, i64)>(FILE)
            .bind(account)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(failed)?;
        Ok(row.map(|(owner, size)| SealedFile { owner, size }))
    }
}

/// Hands files that no record names to the file store, which removes them.
pub(super) async fn retire_files(pool: &PgPool) -> DomainResult<()> {
    sqlx::query(RETIRE_FILES)
        .execute(pool)
        .await
        .map_err(failed)?;
    Ok(())
}
