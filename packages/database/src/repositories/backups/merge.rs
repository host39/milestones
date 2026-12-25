//! One transaction for a fully validated graph. Only an explicit replacement
//! can reuse identities, and only for the same owner and record kind.
mod fields;
mod replace;

use std::collections::BTreeMap;

use std::net::IpAddr;

use milestones_core::{
    BackupTombstone, DomainError, DomainResult, MergeDraft, MergePlan, title_key,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::attachments::{
    ATTACHMENT_QUOTA_EXCEEDED, AttachmentPath, AttachmentQuota, LOCK_CLASS,
};
use crate::repositories::dependencies::lock_graph;
use crate::repositories::dependencies::row::endpoint;
use crate::repositories::labels::row::color as label_color;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::record::{color, reserved};
use crate::repositories::search::terms;
use crate::repositories::views::row::{direction, field, layout, swimlane};
use crate::repositories::{PgBackupRepository, projects, work};

type Tx = Transaction<'static, Postgres>;
const BATCH: usize = 256;

type Document = (Uuid, &'static str, i32, String);

// Never remap an ID that also belongs to this account, even on installations
// with ambiguous legacy claims. The transaction checks the list again.
const FOREIGN_IDS: &str = "SELECT id FROM (
    SELECT id, owner_id FROM record_reservations WHERE id = ANY($1)
    ORDER BY id FOR SHARE
) claims GROUP BY id HAVING bool_and(owner_id <> $2) ORDER BY id";

/// Prepare CPU-intensive search terms on the validation worker, before
/// acquiring any database connection or holding transactional locks.
pub struct PreparedMerge {
    plan: MergePlan,
    documents: Vec<Document>,
    replacement: Option<i64>,
    transfer: Option<Vec<Uuid>>,
    files: BTreeMap<Uuid, Uuid>,
}

impl From<MergePlan> for PreparedMerge {
    fn from(plan: MergePlan) -> Self {
        Self {
            replacement: None,
            transfer: None,
            files: BTreeMap::new(),
            documents: documents(plan.data()),
            plan,
        }
    }
}

impl PreparedMerge {
    /// Run only after an explicit cross-account merge confirmation. The archive
    /// files are already staged under temporary names, keyed by their old IDs.
    pub fn transfer(mut self, foreign: Vec<Uuid>) -> Option<Self> {
        if self.replacement.is_some() || self.transfer.is_some() {
            return None;
        }
        let names = foreign
            .iter()
            .map(|id| (*id, Uuid::now_v7()))
            .collect::<BTreeMap<_, _>>();
        for (_, attachment) in &self.plan.data().attachments {
            if let Some(new) = names.get(&attachment.id()) {
                self.files.insert(attachment.id(), *new);
            }
        }
        for (id, _, _, _) in &mut self.documents {
            if let Some(new) = names.get(id) {
                *id = *new;
            }
        }
        self.plan = self.plan.reassign(&names)?;
        self.transfer = Some(foreign);
        Some(self)
    }

    pub fn replacement(plan: MergePlan, cursor: i64) -> Self {
        let mut prepared = Self::from(plan);
        prepared.replacement = Some(cursor);
        // Keep the public attachment ID while staging a new immutable file.
        for (_, attachment) in &prepared.plan.data().attachments {
            prepared.files.insert(attachment.id(), Uuid::now_v7());
        }
        prepared
    }

    pub fn file_id(&self, id: Uuid) -> Uuid {
        self.files.get(&id).copied().unwrap_or(id)
    }
}

/// Keep all reservations live until the private directory entries are durable.
pub struct ReservedMerge(Tx);

fn failed(_: sqlx::Error) -> DomainError {
    // Database errors can contain uploaded row values.
    DomainError::internal("database.backups.merge.failed", "Backup transaction failed")
}

impl ReservedMerge {
    pub async fn commit(self) -> DomainResult<()> {
        self.0.commit().await.map_err(failed)
    }
}

impl PgBackupRepository {
    /// Internal input to the validation worker, never returned to a client.
    pub async fn transfer_ids(&self, prepared: &PreparedMerge) -> DomainResult<Vec<Uuid>> {
        let ids = prepared
            .plan
            .records()
            .map(|(_, record)| record.id())
            .collect::<Vec<_>>();
        sqlx::query_scalar(FOREIGN_IDS)
            .bind(ids)
            .bind(prepared.plan.owner())
            .fetch_all(&self.0)
            .await
            .map_err(failed)
    }

    /// False means the graph overlaps an existing identity. Do not expose
    /// which ID, kind, deletion state or account caused the conflict.
    pub async fn merge(
        &self,
        prepared: &PreparedMerge,
        peer: Option<IpAddr>,
    ) -> DomainResult<bool> {
        if !prepared.plan.data().attachments.is_empty() {
            return Err(DomainError::internal(
                "database.backups.files.required",
                "Attachment storage is required",
            ));
        }
        let Some(tx) = self.reserve_merge(prepared, peer, None).await? else {
            return Ok(false);
        };
        tx.commit().await?;
        Ok(true)
    }

    pub async fn reserve_merge(
        &self,
        prepared: &PreparedMerge,
        peer: Option<IpAddr>,
        owner_max_bytes: Option<u64>,
    ) -> DomainResult<Option<ReservedMerge>> {
        let owner = prepared.plan.owner();
        let mut tx = if let Some(cursor) = prepared.replacement {
            let mut tx = self.0.begin_exclusive_write(owner).await?;
            let incoming = prepared
                .plan
                .records()
                .map(|(_, record)| record.id())
                .collect::<Vec<_>>();
            if !replace::clear(&mut tx, owner, cursor, &incoming)
                .await
                .map_err(failed)?
            {
                tx.rollback().await.map_err(failed)?;
                self.audit_restore_failure(owner, peer).await;
                return Ok(None);
            }
            tx
        } else {
            self.0.begin_write(owner).await?
        };
        if let Some(ids) = &prepared.transfer {
            let current: Vec<Uuid> = sqlx::query_scalar(FOREIGN_IDS)
                .bind(ids)
                .bind(owner)
                .fetch_all(&mut *tx)
                .await
                .map_err(failed)?;
            if &current != ids {
                tx.rollback().await.map_err(failed)?;
                self.audit_restore_failure(owner, peer).await;
                return Ok(None);
            }
        }
        let files = &prepared.plan.data().attachments;
        if let Some(limit) = owner_max_bytes
            && !files.is_empty()
        {
            let total = files
                .iter()
                .try_fold(0_u64, |sum, (_, file)| sum.checked_add(file.byte_size()))
                .ok_or_else(|| {
                    DomainError::internal(
                        "database.backups.quota.invalid",
                        "Attachment total overflow",
                    )
                })?;
            if let Err(error) = tx.check_quota(owner, limit, total, None).await {
                tx.rollback().await.map_err(failed)?;
                if error.code() == ATTACHMENT_QUOTA_EXCEEDED {
                    self.audit_restore_failure(owner, peer).await;
                }
                return Err(error);
            }
        }
        match self.apply(tx, prepared, peer).await {
            Err(error) if reserved(&error) => {
                self.audit_restore_failure(owner, peer).await;
                Ok(None)
            }
            result => result.map_err(failed),
        }
    }

    async fn apply(
        &self,
        mut tx: Tx,
        prepared: &PreparedMerge,
        peer: Option<IpAddr>,
    ) -> sqlx::Result<Option<ReservedMerge>> {
        let plan = &prepared.plan;
        let owner = plan.owner();
        let data = plan.data();
        if !data.dependencies.is_empty() {
            lock_graph(&mut tx, owner).await?;
        }
        if !data.attachments.is_empty() {
            let ids = data
                .attachments
                .iter()
                .map(|(_, file)| prepared.file_id(file.id()))
                .collect::<Vec<_>>();
            sqlx::query("SELECT pg_advisory_xact_lock($1, key) FROM
                (SELECT DISTINCT hashtext(id::text) AS key FROM unnest($2::uuid[]) AS files(id) ORDER BY key) locks")
                .bind(LOCK_CLASS).bind(ids).execute(&mut *tx).await?;
        }
        // Sorted globally to avoid deadlocks between overlapping batches.
        let mut offsets = BTreeMap::new();
        let records = plan.records().collect::<Vec<_>>();
        for batch in records.chunks(BATCH) {
            let mut insert = QueryBuilder::<Postgres>::new(
                "INSERT INTO records (owner_id, id, kind, revision, created_at, updated_at, deleted_at) ",
            );
            insert.push_values(batch, |mut row, (kind, record)| {
                row.push_bind(owner)
                    .push_bind(record.id())
                    .push_bind(*kind)
                    .push_bind(record.revision())
                    .push_bind(record.created_at().as_microsecond())
                    .push_bind(record.updated_at().as_microsecond())
                    .push_bind(record.deleted_at().map(|at| at.as_microsecond()));
            });
            let inserted = if prepared.replacement.is_some() {
                insert.push(
                    " ON CONFLICT (id) DO UPDATE SET
                    revision_base=records.revision,revision=records.revision+excluded.revision,
                    created_at=excluded.created_at,updated_at=excluded.updated_at,
                    deleted_at=excluded.deleted_at,retired=false
                    WHERE records.owner_id=excluded.owner_id AND records.kind=excluded.kind
                      AND records.revision < 9223372036854775807-excluded.revision
                    RETURNING id, revision_base",
                );
                let rows = insert
                    .build_query_as::<(Uuid, i64)>()
                    .fetch_all(&mut *tx)
                    .await?;
                let count = rows.len();
                offsets.extend(rows);
                count
            } else {
                insert.push(" ON CONFLICT (id) DO NOTHING");
                insert.build().execute(&mut *tx).await?.rows_affected() as usize
            };
            if inserted != batch.len() {
                tx.rollback().await?;
                self.audit_restore_failure(owner, peer).await;
                return Ok(None);
            }
        }
        planning(&mut tx, owner, data).await?;
        if prepared.transfer.is_some() {
            // Backup archives carry no assistant preferences. Default every
            // transferred project to private until its new owner opts in.
            let projects = data
                .projects
                .iter()
                .map(|project| project.id())
                .collect::<Vec<_>>();
            sqlx::query(
                "INSERT INTO assistant_project_preferences (owner_id, project_id, excluded)
                SELECT $1, id, true FROM unnest($2::uuid[]) AS incoming(id)",
            )
            .bind(owner)
            .bind(projects)
            .execute(&mut *tx)
            .await?;
        }
        work_items(&mut tx, owner, data).await?;
        work_links(&mut tx, owner, data).await?;
        fields::insert(&mut tx, owner, data).await?;
        views(&mut tx, owner, data).await?;
        links(&mut tx, owner, data).await?;
        attachments(&mut tx, owner, prepared).await?;
        deleted_paths(&mut tx, owner, data).await?;
        history(&mut tx, owner, data, &offsets).await?;
        index(&mut tx, owner, &prepared.documents).await?;
        // The authenticated caller owns the validated plan. The upload
        // supplies neither the actor nor the observed transport address.
        sqlx::query(
            "INSERT INTO security_audit (actor_id,peer_address,event_type,outcome)
             VALUES ($1,$2::text::inet,'backup.restore','succeeded')",
        )
        .bind(owner)
        .bind(peer.map(|ip| ip.to_string()))
        .execute(&mut *tx)
        .await?;
        Ok(Some(ReservedMerge(tx)))
    }

    async fn audit_restore_failure(&self, owner: Uuid, peer: Option<IpAddr>) {
        // Keep the rejection response when the audit sink is unavailable.
        if sqlx::query(
            "INSERT INTO security_audit (actor_id,peer_address,event_type,outcome)
             VALUES ($1,$2::text::inet,'backup.restore','failed')",
        )
        .bind(owner)
        .bind(peer.map(|ip| ip.to_string()))
        .execute(&self.0)
        .await
        .is_err()
        {
            tracing::warn!("database.backups.restore-audit.failed");
        }
    }
}

async fn links(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    for batch in data.labels.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO labels (owner_id,id,project_id,name,color,description,label_links) ",
        );
        insert.push_values(batch, |mut row, label| {
            row.push_bind(owner)
                .push_bind(label.id())
                .push_bind(label.scope().project_id())
                .push_bind(label.name())
                .push_bind(label_color(label))
                .push_bind(label.description())
                .push_bind(crate::repositories::labels::row::encode_label_links(
                    label.links(),
                ));
        });
        insert.build().execute(&mut **tx).await?;
    }
    for batch in data.assignments.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO label_assignments (owner_id,id,label_id,project_id,work_id,work_kind) ",
        );
        insert.push_values(batch, |mut row, assignment| {
            let work = assignment.scope();
            let kind = if work.parent.task_id().is_some() {
                "subtask"
            } else {
                "task"
            };
            row.push_bind(owner)
                .push_bind(assignment.id())
                .push_bind(assignment.label_id())
                .push_bind(work.parent.project_id())
                .push_bind(work.item_id)
                .push_bind(kind);
        });
        insert.build().execute(&mut **tx).await?;
    }
    for batch in data.dependencies.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO dependencies (owner_id,id,blocker_id,blocker_kind,blocked_id,blocked_kind) ",
        );
        insert.push_values(batch, |mut row, edge| {
            let (blocker, blocker_kind) = endpoint(edge.blocker());
            let (blocked, blocked_kind) = endpoint(edge.blocked());
            row.push_bind(owner)
                .push_bind(edge.id())
                .push_bind(blocker)
                .push_bind(blocker_kind)
                .push_bind(blocked)
                .push_bind(blocked_kind);
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn attachments(tx: &mut Tx, owner: Uuid, prepared: &PreparedMerge) -> sqlx::Result<()> {
    for batch in prepared.plan.data().attachments.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO attachments (owner_id,id,file_id,goal_id,project_id,work_id,work_kind,file_name,media_type,byte_size) ",
        );
        insert.push_values(batch, |mut row, (scope, file)| {
            let path = AttachmentPath::from(*scope);
            row.push_bind(owner)
                .push_bind(file.id())
                .push_bind(prepared.file_id(file.id()))
                .push_bind(path.goal)
                .push_bind(path.project)
                .push_bind(path.work)
                .push_bind(path.kind)
                .push_bind(file.file_name())
                .push_bind(file.media_type())
                .push_bind(file.byte_size() as i64);
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn planning(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    for batch in data.goals.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO goals (owner_id,id,title,description,icon,color,sort_order) ",
        );
        insert.push_values(batch, |mut row, goal| {
            let p = goal.presentation();
            row.push_bind(owner)
                .push_bind(goal.id())
                .push_bind(goal.title())
                .push_bind(&p.description)
                .push_bind(&p.icon)
                .push_bind(color(p))
                .push_bind(i64::from(goal.order()));
        });
        insert.build().execute(&mut **tx).await?;
    }
    for batch in data.projects.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO projects (owner_id,id,goal_id,title,short_description,readme,icon,color,
             archived,status,start_date,end_date) ",
        );
        insert.push_values(batch, |mut row, project| {
            let f = project.fields();
            let p = &f.presentation;
            row.push_bind(owner)
                .push_bind(project.id())
                .push_bind(project.goal_id())
                .push_bind(&f.title)
                .push_bind(&p.description)
                .push_bind(&f.readme)
                .push_bind(&p.icon)
                .push_bind(color(p))
                .push_bind(f.archived)
                .push_bind(projects::status(project.status()))
                .push_bind(f.schedule.start().map(|d| d.to_string()))
                .push_unseparated("::date")
                .push_bind(f.schedule.end().map(|d| d.to_string()))
                .push_unseparated("::date");
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn work_items(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    for batch in data.work.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO work_items (owner_id,project_id,parent_id,id,kind,title,description,status,
             priority,estimate_points,tracked_minutes,sort_order,start_date,due_date,title_key) "
        );
        insert.push_values(batch, |mut row, (parent, item)| {
            let f = item.fields();
            let d = &f.details;
            row.push_bind(owner)
                .push_bind(parent.project_id())
                .push_bind(parent.task_id())
                .push_bind(item.id())
                .push_bind(if parent.task_id().is_some() {
                    "subtask"
                } else {
                    "task"
                })
                .push_bind(&f.title)
                .push_bind(&d.description)
                .push_bind(work::status(item.status()))
                .push_bind(work::priority(d.priority))
                .push_bind(d.estimate.map(|v| v.points()))
                .push_bind(d.tracked_minutes.map(i64::from))
                .push_bind(i64::from(f.order))
                .push_bind(d.schedule.start().map(|v| v.to_string()))
                .push_unseparated("::date")
                .push_bind(d.schedule.end().map(|v| v.to_string()))
                .push_unseparated("::date")
                .push_bind(title_key(&f.title));
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn work_links(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    let mut entries = Vec::new();
    for (parent, item) in &data.work {
        if let Some(links) = data.work_links.get(&item.id()) {
            let kind = if parent.task_id().is_some() {
                "subtask"
            } else {
                "task"
            };
            for (position, link) in (0_i32..).zip(links.as_slice()) {
                entries.push((parent.project_id(), item.id(), kind, position, link));
            }
        }
    }
    for batch in entries.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO work_links (owner_id,project_id,work_id,kind,position,app,server,remote_id) ",
        );
        insert.push_values(
            batch.iter().copied(),
            |mut row, (project, work, kind, position, link)| {
                row.push_bind(owner)
                    .push_bind(project)
                    .push_bind(work)
                    .push_bind(kind)
                    .push_bind(position)
                    .push_bind(link.app().as_str())
                    .push_bind(link.server())
                    .push_bind(link.id());
            },
        );
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn views(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    for batch in data.views.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO project_views (owner_id,id,project_id,title,layout,sort_order,task_filter,
             sort_field,sort_direction,then_field,then_direction,board_column_field_id,roadmap_start_field_id,roadmap_end_field_id,board_swimlane,table_grouping,table_column_widths,table_columns) ",
        );
        insert.push_values(batch, |mut row, view| {
            let sort = view.sort().levels();
            row.push_bind(owner)
                .push_bind(view.id())
                .push_bind(view.project_id())
                .push_bind(view.title())
                .push_bind(layout(view.layout()))
                .push_bind(i64::from(view.order()))
                .push_bind(view.filter())
                .push_bind(sort.first().map(field))
                .push_bind(sort.first().map(direction))
                .push_bind(sort.get(1).map(field))
                .push_bind(sort.get(1).map(direction))
                .push_bind(view.board_column_field_id())
                .push_bind(view.roadmap_start_field_id())
                .push_bind(view.roadmap_end_field_id())
                .push_bind(swimlane(view.board_swimlane()))
                .push_bind(view.table_grouping().as_str())
                .push_bind(sqlx::types::Json(view.table_column_widths()))
                .push_bind(view.table_columns());
        });
        insert.build().execute(&mut **tx).await?;
    }
    let visible = data
        .views
        .iter()
        .flat_map(|view| {
            view.visible_field_ids()
                .iter()
                .map(|field| (view.project_id(), view.id(), *field))
        })
        .collect::<Vec<_>>();
    for batch in visible.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO view_visible_fields (owner_id,project_id,view_id,field_id) ",
        );
        insert.push_values(batch, |mut row, &(project, view, field)| {
            row.push_bind(owner)
                .push_bind(project)
                .push_bind(view)
                .push_bind(field);
        });
        insert.build().execute(&mut **tx).await?;
    }
    for batch in data.wip_limits.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO board_wip_limits (owner_id,project_id,view_id,lane_kind,lane_id,max_items) ",
        );
        insert.push_values(batch, |mut row, entry| {
            let (kind, id) = entry.limit.lane.key();
            row.push_bind(owner)
                .push_bind(entry.project)
                .push_bind(entry.view)
                .push_bind(kind)
                .push_bind(id)
                .push_bind(i64::from(entry.limit.max_items));
        });
        insert.build().execute(&mut **tx).await?;
    }
    for batch in data.ranks.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO view_task_order (owner_id,project_id,view_id,task_id,rank) ",
        );
        insert.push_values(batch, |mut row, entry| {
            row.push_bind(owner)
                .push_bind(entry.project)
                .push_bind(entry.view)
                .push_bind(entry.task)
                .push_bind(entry.rank);
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn deleted_paths(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    let paths = data
        .tombstones
        .iter()
        .filter_map(|item| match item {
            BackupTombstone::Work(parent, record) => Some((*parent, record.id(), item.header().0)),
            _ => None,
        })
        .collect::<Vec<_>>();
    for batch in paths.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO deleted_work_scope (owner_id,id,kind,project_id,parent_id) ",
        );
        insert.push_values(batch.iter().copied(), |mut row, (parent, id, kind)| {
            row.push_bind(owner)
                .push_bind(id)
                .push_bind(kind)
                .push_bind(parent.project_id())
                .push_bind(parent.task_id());
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn history(
    tx: &mut Tx,
    owner: Uuid,
    data: &MergeDraft,
    offsets: &BTreeMap<Uuid, i64>,
) -> sqlx::Result<()> {
    for batch in data.history.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO record_activity (owner_id, user_id, record_id, kind, revision, occurred_at,
             title,description,icon,color,sort_order,goal_link,readme,start_date,end_date,archived,
             status,progress,views,priority,estimate,tracked_minutes,fields,custom_fields,links,assignees,project,deleted,source) "
        );
        insert.push_values(batch, |mut row, event| {
            row.push_bind(owner)
                .push_bind(owner)
                .push_bind(event.id)
                .push_bind(event.kind)
                .push_bind(event.revision + offsets.get(&event.id).copied().unwrap_or(0))
                .push_bind(event.at.as_microsecond());
            for field in [
                "title",
                "description",
                "icon",
                "color",
                "sortOrder",
                "goalLink",
                "readme",
                "startDate",
                "endDate",
                "archived",
                "status",
                "progress",
                "views",
                "priority",
                "estimate",
                "trackedMinutes",
                "fields",
                "customFields",
                "links",
                "assignees",
                "project",
                "deleted",
            ] {
                row.push_bind(event.changes.contains(&field));
            }
            row.push_bind(event.source.map(milestones_core::ActivitySource::as_str));
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

fn documents(data: &MergeDraft) -> Vec<Document> {
    let mut documents = Vec::new();
    for label in &data.labels {
        documents.push((label.id(), "label", 2, terms(label.name())));
    }
    for goal in &data.goals {
        documents.push((goal.id(), "goal", 3, terms(goal.title())));
        documents.push((
            goal.id(),
            "goal",
            1,
            terms(&goal.presentation().description),
        ));
    }
    for project in &data.projects {
        let f = project.fields();
        let body = format!("{}\n{}", f.presentation.description, f.readme);
        documents.push((project.id(), "project", 3, terms(&f.title)));
        documents.push((project.id(), "project", 1, terms(&body)));
    }
    for (parent, item) in &data.work {
        if parent.task_id().is_none() {
            documents.push((item.id(), "task", 3, terms(&item.fields().title)));
            documents.push((
                item.id(),
                "task",
                1,
                terms(&item.fields().details.description),
            ));
        }
    }
    documents
}

async fn index(tx: &mut Tx, owner: Uuid, documents: &[Document]) -> sqlx::Result<()> {
    for batch in documents.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO search_documents (owner_id,id,kind,weight,terms) ",
        );
        insert.push_values(batch, |mut row, (id, kind, weight, text)| {
            row.push_bind(owner)
                .push_bind(*id)
                .push_bind(*kind)
                .push_bind(*weight)
                .push_bind(text);
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}
