//! Turns encryption on and off. Both directions replace everything the account has in one
//! transaction, so there is never a half converted account.

use std::collections::{BTreeMap, HashSet};

use futures_util::TryStreamExt;
use milestones_core::domains::sealed::{
    ACCOUNT_ENCRYPTED, RecordKind, SEALED_CONFLICT, SealedChange, history_changed,
};
use milestones_core::{DomainError, DomainResult};
use sqlx::types::{Json, JsonValue};
use sqlx::{AssertSqlSafe, PgPool, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;
use crate::repositories::record::reserved;
use crate::repositories::sealed::{
    Columns, IS_ENCRYPTED, id_reserved, invalid, notify, quota, write,
};
use crate::repositories::search::terms;

const BATCH: usize = 2000;

/// Rows by table, as JSON objects with a key for each column.
pub type Tables = BTreeMap<&'static str, Vec<JsonValue>>;

/// The tables with the planning content of an account and their columns, parents first.
const TABLES: [(&str, &str); 24] = [
    (
        "records",
        "id, owner_id, kind, created_at, updated_at, deleted_at, revision, revision_base, retired",
    ),
    (
        "goals",
        "id, owner_id, kind, sort_order, color, title, description, icon",
    ),
    (
        "projects",
        "id, owner_id, kind, goal_id, color, start_date, end_date, archived, title,
         short_description, readme, icon, status",
    ),
    (
        "project_progress_samples",
        "owner_id, project_id, day, done, total",
    ),
    (
        "assistant_project_preferences",
        "owner_id, project_id, project_kind, excluded",
    ),
    (
        "project_fields",
        "id, owner_id, project_id, kind, sort_order, auto_duration_days, auto_break_days, title,
         field_type, unit",
    ),
    (
        "project_field_options",
        "owner_id, project_id, field_id, id, field_type, sort_order, color, name, description",
    ),
    (
        "project_field_iterations",
        "owner_id, project_id, field_id, id, field_type, ordinal, duration_days, first_date,
         last_date, previous_end, name",
    ),
    (
        "project_views",
        "id, owner_id, project_id, kind, sort_order, board_column_field_id,
         roadmap_start_field_id, roadmap_end_field_id, title, layout, board_swimlane, task_filter,
         sort_field, sort_direction, then_field, then_direction, table_grouping,
         table_column_widths, table_columns",
    ),
    (
        "view_visible_fields",
        "owner_id, project_id, view_id, field_id",
    ),
    (
        "board_wip_limits",
        "owner_id, project_id, view_id, lane_id, lane_kind, max_items",
    ),
    (
        "work_items",
        "id, owner_id, project_id, parent_id, parent_kind, kind, estimate_points, tracked_minutes,
         sort_order, start_date, due_date, title, title_key, description, status, priority",
    ),
    (
        "work_links",
        "owner_id, project_id, work_id, kind, position, app, server, remote_id",
    ),
    (
        "work_assignees",
        "owner_id, project_id, work_id, account_id, kind",
    ),
    (
        "task_comments",
        "id, owner_id, project_id, task_id, task_kind, author_id, created_at, body",
    ),
    (
        "task_field_values",
        "owner_id, project_id, task_id, task_kind, field_id, field_type, number_value, date_value,
         option_id, iteration_id, text_value",
    ),
    (
        "view_task_order",
        "owner_id, project_id, view_id, task_id, task_kind, rank",
    ),
    (
        "status_updates",
        "id, owner_id, record_id, author_id, kind, created_at, edited_at, start_date, target_date,
         state, note",
    ),
    (
        "attachments",
        "id, owner_id, kind, goal_id, project_id, work_id, work_kind, file_id, byte_size,
         file_name, media_type",
    ),
    (
        "labels",
        "id, owner_id, project_id, kind, color, name, description, label_links",
    ),
    (
        "label_assignments",
        "id, owner_id, project_id, work_id, label_id, active, kind, work_kind",
    ),
    (
        "dependencies",
        "id, owner_id, blocker_id, blocked_id, active, kind, blocker_kind, blocked_kind",
    ),
    (
        "record_activity",
        "revision, occurred_at, owner_id, record_id, user_id, title, description, icon, color,
         sort_order, goal_link, readme, start_date, end_date, archived, status, progress, views,
         deleted, priority, estimate, tracked_minutes, fields, custom_fields, links, assignees,
         project, kind, source",
    ),
    (
        "assistant_replies",
        "owner_id, id, created_at, prompt, reply",
    ),
];

/// What else goes when the records go. The rest follows by cascade.
const BEFORE_CLEAR: [&str; 7] = [
    "INSERT INTO retired_attachments (owner_id, file_id)
       SELECT owner_id, file_id FROM attachments WHERE owner_id = $1",
    "DELETE FROM search_documents WHERE owner_id = $1",
    "DELETE FROM deleted_work_scope WHERE owner_id = $1",
    "DELETE FROM record_changes WHERE owner_id = $1",
    "UPDATE mcp_actions SET undo = NULL WHERE owner_id = $1 AND undo IS NOT NULL",
    // An archive has the content too.
    "DELETE FROM backup_exports WHERE owner_id = $1",
    "DELETE FROM members WHERE account_id = $1 AND accepted_at IS NULL",
];

const SHARES: &str = "SELECT EXISTS (SELECT FROM members m
       JOIN records r ON r.id = m.record_id AND r.deleted_at IS NULL
       WHERE m.owner_id = $1 OR (m.account_id = $1 AND m.accepted_at IS NOT NULL))";

const SHARES_SEALED: &str = "SELECT
       EXISTS (SELECT FROM sealed_spaces WHERE owner_id = $1 AND kind <> 'account')
       OR EXISTS (SELECT FROM sealed_members WHERE account_id = $1 AND accepted_at IS NOT NULL)";

const POSITION: &str =
    "SELECT history, seq FROM sealed_spaces WHERE id = $1 AND kind = 'account' FOR UPDATE";

const LIVE_RECORDS: &str = "SELECT kind, id FROM sealed_records WHERE space_id = $1 AND sealed IS NOT NULL AND NOT removed AND kind <> 'inbox'";

const CLEAR_SEALED: [&str; 7] = [
    "SELECT set_config('milestones.replace_owner', $1::uuid::text, true)",
    "DELETE FROM sealed_members WHERE account_id = $1",
    "DELETE FROM sealed_records WHERE space_id = $1",
    "INSERT INTO retired_attachments (owner_id, file_id)
       SELECT owner_id, id FROM sealed_files WHERE owner_id = $1",
    "DELETE FROM sealed_files WHERE owner_id = $1",
    "DELETE FROM sealed_spaces WHERE owner_id = $1",
    "DELETE FROM sealed_accounts WHERE owner_id = $1",
];

// The decrypted files that the attachments name stay where they are.
const KEEP_FILES: &str = "DELETE FROM retired_attachments WHERE owner_id = $1
       AND file_id IN (SELECT file_id FROM attachments WHERE owner_id = $1)";

const MISSING_FILE: &str = "SELECT EXISTS (
       SELECT FROM unnest($2::uuid[], $3::bigint[]) AS a(id, size)
       LEFT JOIN sealed_files f ON f.id = a.id AND f.owner_id = $1 AND f.plain AND f.byte_size = a.size
       WHERE f.id IS NULL)";

/// Every record of an account, sealed for its own space.
pub type SealedInput = Vec<SealedChange>;

fn sharing_active() -> DomainError {
    DomainError::business_rule(
        "Stop sharing first: remove the people from your goals and projects, and leave those of others.",
        "SHARING_ACTIVE",
    )
}

#[derive(Clone, Debug)]
pub struct PgConversionRepository {
    pool: PgPool,
    sealed_max_bytes: u64,
}

/// Nobody else reads or writes the plaintext of the account until this ends. Dropping it changes
/// nothing.
pub struct Conversion {
    sealed_max_bytes: u64,
    tx: Transaction<'static, Postgres>,
    owner: Uuid,
}

impl PgConversionRepository {
    pub fn new(pool: PgPool, sealed_max_bytes: u64) -> Self {
        Self {
            pool,
            sealed_max_bytes,
        }
    }

    pub async fn begin(&self, owner: Uuid) -> DomainResult<Conversion> {
        Ok(Conversion {
            sealed_max_bytes: self.sealed_max_bytes,
            tx: self.pool.begin_exclusive_write(owner).await?,
            owner,
        })
    }

    /// The size of a file of the account that is not encrypted.
    pub async fn plain_file(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<i64>> {
        sqlx::query_scalar(
            "SELECT a.byte_size FROM attachments a JOIN records r USING (owner_id, id, kind)
             WHERE a.owner_id = $1 AND a.file_id = $2 AND r.deleted_at IS NULL",
        )
        .bind(owner)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)
    }
}

impl Conversion {
    async fn check(&mut self, question: &'static str) -> DomainResult<bool> {
        sqlx::query_scalar(question)
            .bind(self.owner)
            .fetch_one(&mut *self.tx)
            .await
            .map_err(failed)
    }

    async fn run(&mut self, statement: &'static str) -> DomainResult<()> {
        sqlx::query(statement)
            .bind(self.owner)
            .execute(&mut *self.tx)
            .await
            .map_err(failed)?;
        Ok(())
    }

    /// The account can be encrypted: it is not yet, and shares nothing.
    pub async fn require_ready(&mut self) -> DomainResult<()> {
        if self.check(IS_ENCRYPTED).await? {
            return Err(DomainError::business_rule(
                "This account is encrypted already.",
                ACCOUNT_ENCRYPTED,
            ));
        }
        if self.check(SHARES).await? {
            return Err(sharing_active());
        }
        Ok(())
    }

    /// Everything the account has in plaintext, always in the same order.
    pub async fn tables(&mut self) -> DomainResult<Tables> {
        let mut tables = Tables::new();
        for (table, columns) in TABLES {
            let query = format!(
                "SELECT to_jsonb(t) FROM (SELECT {columns} FROM {table} WHERE owner_id = $1) t
                 ORDER BY to_jsonb(t)::text COLLATE \"C\""
            );
            let rows = sqlx::query_scalar::<_, JsonValue>(AssertSqlSafe(query))
                .bind(self.owner)
                .fetch_all(&mut *self.tx)
                .await
                .map_err(failed)?;
            tables.insert(table, rows);
        }
        Ok(tables)
    }

    /// Puts `records` in the place of the plaintext. The caller has compared the two.
    pub async fn encrypt(mut self, records: &SealedInput) -> DomainResult<()> {
        self.require_ready().await?;
        quota::conversion(records, self.sealed_max_bytes)?;
        sqlx::query("SELECT set_config('milestones.replace_owner', $1::uuid::text, true)")
            .bind(self.owner)
            .execute(&mut *self.tx)
            .await
            .map_err(failed)?;
        for statement in BEFORE_CLEAR {
            self.run(statement).await?;
        }
        for (table, _) in TABLES.iter().rev() {
            sqlx::query(AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE owner_id = $1"
            )))
            .bind(self.owner)
            .execute(&mut *self.tx)
            .await
            .map_err(failed)?;
        }
        // RSAuth can remove the vault during the upload. The foreign key makes this
        // insert and a concurrent removal mutually exclusive, rolling this change back.
        sqlx::query("INSERT INTO sealed_accounts (owner_id) VALUES ($1)")
            .bind(self.owner)
            .execute(&mut *self.tx)
            .await
            .map_err(|error| {
                if error.as_database_error().and_then(|db| db.constraint())
                    == Some("sealed_accounts_vault_fk")
                {
                    DomainError::business_rule(
                        "The vault was removed. Reload the account.",
                        "ENCRYPTION_OFF",
                    )
                } else {
                    failed(error)
                }
            })?;
        self.run("INSERT INTO sealed_spaces (id, owner_id, kind) VALUES ($1, $1, 'account')")
            .await?;
        for batch in records.chunks(BATCH) {
            let columns: Columns<'_> = batch.iter().collect();
            if !write(&mut self.tx, &columns, None).await? {
                return Err(DomainError::validation("Send each record once.").with_field("records"));
            }
        }
        notify(&mut self.tx, self.owner).await?;
        self.tx.commit().await.map_err(failed)
    }

    /// Puts `tables` in the place of the sealed records, which are still those at `position`.
    pub async fn decrypt(
        mut self,
        history: Uuid,
        position: i64,
        sent: HashSet<(RecordKind, Uuid)>,
        tables: &Tables,
    ) -> DomainResult<()> {
        let current: Option<(Uuid, i64)> = sqlx::query_as(POSITION)
            .bind(self.owner)
            .fetch_optional(&mut *self.tx)
            .await
            .map_err(failed)?;
        if current.is_some_and(|(id, _)| id != history) {
            return Err(history_changed());
        }
        if current != Some((history, position)) {
            return Err(DomainError::business_rule(
                "Another device changed something. Load the changes and try again.",
                SEALED_CONFLICT,
            ));
        }
        if self.check(SHARES_SEALED).await? {
            return Err(sharing_active());
        }
        self.require_records(sent).await?;
        self.require_files(tables).await?;
        for statement in CLEAR_SEALED {
            self.run(statement).await?;
        }
        self.insert(tables).await?;
        self.run(KEEP_FILES).await?;
        notify(&mut self.tx, self.owner).await?;
        self.tx.commit().await.map_err(failed)
    }

    /// POSITION locked the space against pushes. Only rows with a plaintext counterpart are required.
    async fn require_records(&mut self, mut sent: HashSet<(RecordKind, Uuid)>) -> DomainResult<()> {
        let incomplete = || {
            DomainError::validation("Send every record of the account once.").with_field("records")
        };
        let mut live = sqlx::query_as::<_, (String, Uuid)>(LIVE_RECORDS)
            .bind(self.owner)
            .fetch(&mut *self.tx);
        while let Some((kind, id)) = live.try_next().await.map_err(failed)? {
            if !sent.remove(&(kind.parse().map_err(|kind: String| invalid(kind))?, id)) {
                return Err(incomplete());
            }
        }
        if !sent.is_empty() {
            return Err(incomplete());
        }
        Ok(())
    }

    async fn require_files(&mut self, tables: &Tables) -> DomainResult<()> {
        let mut ids = Vec::new();
        let mut sizes = Vec::new();
        for row in &tables["attachments"] {
            ids.push(uuid(row, "file_id")?);
            sizes.push(
                row["byte_size"]
                    .as_i64()
                    .ok_or_else(|| invalid("byte_size"))?,
            );
        }
        let missing: bool = sqlx::query_scalar(MISSING_FILE)
            .bind(self.owner)
            .bind(&ids)
            .bind(&sizes)
            .fetch_one(&mut *self.tx)
            .await
            .map_err(failed)?;
        if missing {
            return Err(DomainError::business_rule(
                "Upload the file again.",
                "FILE_MISSING",
            ));
        }
        Ok(())
    }

    async fn insert(&mut self, tables: &Tables) -> DomainResult<()> {
        for (table, columns) in TABLES {
            let rows = tables.get(table).map_or(&[][..], Vec::as_slice);
            // The account of an assignee may be gone by now.
            let known = match table {
                "work_assignees" => " WHERE account_id IN (SELECT id FROM auth.users)",
                _ => "",
            };
            for batch in rows.chunks(BATCH) {
                sqlx::query(AssertSqlSafe(format!(
                    "INSERT INTO {table} ({columns})
                     SELECT {columns} FROM jsonb_populate_recordset(NULL::{table}, $1){known}"
                )))
                .bind(Json(batch))
                .execute(&mut *self.tx)
                .await
                .map_err(refused)?;
            }
        }
        for batch in documents(tables)?.chunks(BATCH) {
            let mut insert = QueryBuilder::<Postgres>::new(
                "INSERT INTO search_documents (owner_id, id, kind, weight, terms) ",
            );
            insert.push_values(batch, |mut row, (id, kind, weight, text)| {
                row.push_bind(self.owner)
                    .push_bind(*id)
                    .push_bind(*kind)
                    .push_bind(*weight)
                    .push_bind(text);
            });
            insert
                .build()
                .execute(&mut *self.tx)
                .await
                .map_err(failed)?;
        }
        Ok(())
    }
}

/// The records contradict each other, for example a task without its project.
fn refused(error: sqlx::Error) -> DomainError {
    if reserved(&error)
        || error.as_database_error().and_then(|db| db.constraint()) == Some("records_pkey")
    {
        return id_reserved();
    }
    let sqlstate = error.as_database_error().and_then(|error| error.code());
    if !sqlstate
        .as_ref()
        .is_some_and(|code| code.starts_with("23") || code.starts_with("22"))
    {
        return failed(error);
    }
    tracing::warn!(sqlstate = ?sqlstate, "database.sealed.plain.refused");
    DomainError::validation("The records do not fit together.").with_field("records")
}

fn failed(error: sqlx::Error) -> DomainError {
    // PostgreSQL diagnostics can contain the values of rows rejected during conversion.
    let detail = error
        .as_database_error()
        .and_then(|error| error.code())
        .map_or_else(
            || "PostgreSQL conversion failed".to_owned(),
            |code| format!("PostgreSQL conversion failed with SQLSTATE {code}"),
        );
    DomainError::internal("database.sealed.failed", detail)
}

fn text<'a>(row: &'a JsonValue, column: &'static str) -> DomainResult<&'a str> {
    row[column].as_str().ok_or_else(|| invalid(column))
}

fn uuid(row: &JsonValue, column: &'static str) -> DomainResult<Uuid> {
    text(row, column)?.parse().map_err(|_| invalid(column))
}

type Document = (Uuid, &'static str, i32, String);

/// What the search finds. Deleted records are not in it.
fn documents(tables: &Tables) -> DomainResult<Vec<Document>> {
    let mut live = HashSet::new();
    for row in &tables["records"] {
        if row["deleted_at"].is_null() {
            live.insert(uuid(row, "id")?);
        }
    }
    let mut documents = Vec::new();
    for (table, kind, name, body) in [
        ("goals", "goal", "title", &["description"][..]),
        (
            "projects",
            "project",
            "title",
            &["short_description", "readme"],
        ),
        ("work_items", "task", "title", &["description"]),
        ("labels", "label", "name", &[]),
    ] {
        for row in &tables[table] {
            let id = uuid(row, "id")?;
            if !live.contains(&id) || (table == "work_items" && text(row, "kind")? != kind) {
                continue;
            }
            let weight = if body.is_empty() { 2 } else { 3 };
            documents.push((id, kind, weight, terms(text(row, name)?)));
            if !body.is_empty() {
                let parts = body
                    .iter()
                    .map(|column| text(row, column))
                    .collect::<DomainResult<Vec<_>>>()?;
                documents.push((id, kind, 1, terms(&parts.join("\n"))));
            }
        }
    }
    Ok(documents)
}
