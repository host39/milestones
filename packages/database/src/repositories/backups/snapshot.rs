use std::collections::BTreeMap;
use std::io::Read;

use futures_util::TryStreamExt;
use milestones_core::{BoxError, MAX_BACKUP_ATTACHMENTS, MAX_BACKUP_DATA_BYTES, MAX_BACKUP_ROWS};
use sqlx::Row;
use tokio::io::{AsyncWrite, AsyncWriteExt, BufWriter};
use uuid::Uuid;

use crate::repositories::{BackupAttempt, PgBackupRepository};

pub struct Snapshot {
    // Lengths in query order. The scratch file contains exactly the UTF-8 bytes of each row.
    lengths: Vec<(&'static str, Vec<u32>)>,
    pub attachments: Vec<String>,
    /// Local identities captured alongside attachment metadata. Never serialize these.
    pub files: BTreeMap<Uuid, Uuid>,
}

impl Snapshot {
    /// Replay one record at a time after the read transaction has closed.
    pub fn rows(
        self,
        mut input: impl Read,
    ) -> impl Iterator<Item = Result<(&'static str, String), BoxError>> {
        self.lengths
            .into_iter()
            .flat_map(|(name, sizes)| sizes.into_iter().map(move |size| (name, size)))
            .map(move |(name, size)| {
                let mut bytes = vec![0; size as usize];
                input.read_exact(&mut bytes)?;
                Ok((name, String::from_utf8(bytes)?))
            })
    }
}

// Every column is intentional. Never serialize a database row wholesale.
macro_rules! records {
    ($table:literal, $columns:literal) => {
        records!($table, $columns, "a.project_id = ANY($2)")
    };
    ($table:literal, $columns:literal, $scope:literal) => {
        concat!(
            r#"SELECT row_to_json(item)::text FROM (
               SELECT r.id, (r.revision-r.revision_base)::text AS revision, r.created_at AS "createdAt", r.updated_at AS "updatedAt", "#,
            $columns, " FROM ", $table,
            " a JOIN records r USING (owner_id, id, kind)
              WHERE r.owner_id = $1 AND r.deleted_at IS NULL AND ($2::uuid[] IS NULL OR ",
            $scope, ") ORDER BY r.id) item"
        )
    };
}

const COLLECTIONS: &[(&str, &str)] = &[
    (
        "goals",
        records!(
            "goals",
            r#"title, description, color, icon, sort_order AS "sortOrder""#,
            "a.id IN (SELECT goal_id FROM projects WHERE owner_id = $1 AND id = ANY($2))"
        ),
    ),
    (
        "projects",
        records!(
            "projects",
            r#"title, goal_id AS "goalId", short_description AS "shortDescription",
        readme, icon, color, start_date AS "startDate", end_date AS "endDate", archived, status"#,
            "a.id = ANY($2)"
        ),
    ),
    (
        "fields",
        records!(
            "project_fields",
            r#"project_id AS "projectId", title, field_type AS "fieldType",
        sort_order AS "sortOrder", unit,
               auto_duration_days AS "autoDurationDays", auto_break_days AS "autoBreakDays""#
        ),
    ),
    (
        "fieldOptions",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT o.id, o.project_id AS "projectId", o.field_id AS "fieldId", o.field_type AS "fieldType",
          o.sort_order AS "sortOrder", o.name, o.color, o.description
        FROM project_field_options o
        JOIN records f ON f.owner_id = o.owner_id AND f.id = o.field_id
          AND f.kind = 'project_field' AND f.deleted_at IS NULL
        JOIN records p ON p.owner_id = o.owner_id AND p.id = o.project_id
          AND p.kind = 'project' AND p.deleted_at IS NULL
        WHERE o.owner_id = $1 AND o.sort_order IS NOT NULL
          AND ($2::uuid[] IS NULL OR o.project_id = ANY($2))
        ORDER BY o.project_id, o.field_id, o.sort_order) item"#,
    ),
    (
        "fieldIterations",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT i.id, i.project_id AS "projectId", i.field_id AS "fieldId", i.field_type AS "fieldType",
          i.ordinal, i.first_date AS "firstDate", i.last_date AS "lastDate", i.duration_days AS "durationDays", i.name
        FROM project_field_iterations i
        JOIN records f ON f.owner_id = i.owner_id AND f.id = i.field_id
          AND f.kind = 'project_field' AND f.deleted_at IS NULL
        JOIN records p ON p.owner_id = i.owner_id AND p.id = i.project_id
          AND p.kind = 'project' AND p.deleted_at IS NULL
        WHERE i.owner_id = $1 AND ($2::uuid[] IS NULL OR i.project_id = ANY($2)) ORDER BY i.project_id, i.field_id, i.ordinal) item"#,
    ),
    (
        "views",
        records!(
            "project_views",
            r#"project_id AS "projectId", title, layout, task_filter AS "taskFilter",
        sort_order AS "sortOrder", sort_field AS "sortField", sort_direction AS "sortDirection",
        then_field AS "thenField", then_direction AS "thenDirection", board_column_field_id AS "boardColumnFieldId",
        roadmap_start_field_id AS "roadmapStartFieldId", roadmap_end_field_id AS "roadmapEndFieldId",
        board_swimlane AS "boardSwimlane", table_grouping AS "tableGrouping", table_column_widths AS "tableColumnWidths", table_columns AS "tableColumns""#
        ),
    ),
    (
        "viewVisibleFields",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT s.project_id AS "projectId", s.view_id AS "viewId", s.field_id AS "fieldId"
        FROM view_visible_fields s
        JOIN records v ON v.owner_id=s.owner_id AND v.id=s.view_id AND v.kind='project_view' AND v.deleted_at IS NULL
        JOIN records f ON f.owner_id=s.owner_id AND f.id=s.field_id AND f.kind='project_field' AND f.deleted_at IS NULL
        JOIN records p ON p.owner_id=s.owner_id AND p.id=s.project_id AND p.kind='project' AND p.deleted_at IS NULL
        WHERE s.owner_id=$1 AND ($2::uuid[] IS NULL OR s.project_id=ANY($2))
        ORDER BY s.view_id, s.field_id) item"#,
    ),
    (
        "viewWipLimits",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT l.project_id AS "projectId", l.view_id AS "viewId", l.lane_kind AS "laneKind",
          NULLIF(l.lane_id, '00000000-0000-0000-0000-000000000000'::uuid) AS "laneId",
          l.max_items AS "maxItems"
        FROM board_wip_limits l
        JOIN records v ON v.owner_id = l.owner_id AND v.id = l.view_id
          AND v.kind = 'project_view' AND v.deleted_at IS NULL
        JOIN records p ON p.owner_id = l.owner_id AND p.id = l.project_id
          AND p.kind = 'project' AND p.deleted_at IS NULL
        WHERE l.owner_id = $1 AND ($2::uuid[] IS NULL OR l.project_id = ANY($2))
        ORDER BY l.view_id, l.lane_kind, l.lane_id) item"#,
    ),
    (
        "tasks",
        records!(
            "work_items",
            r#"project_id AS "projectId", parent_id AS "parentId", title,
        description, status, priority, sort_order AS "sortOrder", start_date AS "startDate",
        due_date AS "dueDate", estimate_points AS "estimatePoints", tracked_minutes AS "trackedMinutes""#
        ),
    ),
    (
        "workLinks",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT l.project_id AS "projectId", l.work_id AS "workId", l.kind AS "workKind",
          l.position, l.app, l.server, l.remote_id AS "remoteId"
        FROM work_links l
        JOIN records r ON r.owner_id=l.owner_id AND r.id=l.work_id AND r.kind=l.kind
        WHERE l.owner_id=$1 AND r.deleted_at IS NULL
          AND ($2::uuid[] IS NULL OR l.project_id=ANY($2))
        ORDER BY l.work_id, l.position) item"#,
    ),
    (
        "labels",
        records!(
            "labels",
            r#"project_id AS "projectId", name, description, color, label_links AS "labelLinks""#,
            "a.project_id = ANY($2) OR (a.project_id IS NULL AND a.id IN (
                SELECT label_id FROM label_assignments
                WHERE owner_id = $1 AND project_id = ANY($2) AND active))"
        ),
    ),
    (
        "labelAssignments",
        records!(
            "label_assignments",
            r#"project_id AS "projectId", work_id AS "workId",
        work_kind AS "workKind", label_id AS "labelId""#
        ),
    ),
    (
        "dependencies",
        concat!(
            "WITH targets AS (
                SELECT r.id FROM records r
                LEFT JOIN work_items w ON w.owner_id = r.owner_id AND w.id = r.id
                WHERE r.owner_id = $1 AND r.deleted_at IS NULL
                  AND (r.id = ANY($2::uuid[]) OR w.project_id = ANY($2))
            ) ",
            records!(
                "dependencies",
                r#"blocker_id AS "blockerId", blocker_kind AS "blockerKind",
                blocked_id AS "blockedId", blocked_kind AS "blockedKind""#,
                "(a.blocker_id IN (SELECT id FROM targets) AND a.blocked_id IN (SELECT id FROM targets))"
            )
        ),
    ),
    (
        "attachments",
        r#"SELECT row_to_json(item)::text, a.id, a.file_id
        FROM attachments a JOIN records r USING (owner_id, id, kind)
        CROSS JOIN LATERAL (
            SELECT r.id, (r.revision-r.revision_base)::text AS revision, r.created_at AS "createdAt", r.updated_at AS "updatedAt",
              a.goal_id AS "goalId", a.project_id AS "projectId", a.work_id AS "workId", a.work_kind AS "workKind",
              a.file_name AS name, a.media_type AS "mimeType", a.byte_size AS size
        ) item
        WHERE r.owner_id = $1 AND r.deleted_at IS NULL
          AND ($2::uuid[] IS NULL OR a.project_id = ANY($2)) ORDER BY r.id"#,
    ),
    (
        "fieldValues",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT v.project_id AS "projectId", v.task_id AS "taskId", v.field_id AS "fieldId",
          v.field_type AS "fieldType", v.text_value AS "textValue", v.date_value AS "dateValue",
          v.number_value AS "numberValue", v.option_id AS "optionId", v.iteration_id AS "iterationId"
        FROM task_field_values v
        JOIN records t ON t.owner_id = v.owner_id AND t.id = v.task_id AND t.deleted_at IS NULL
        JOIN records f ON f.owner_id = v.owner_id AND f.id = v.field_id AND f.deleted_at IS NULL
        WHERE v.owner_id = $1 AND ($2::uuid[] IS NULL OR v.project_id = ANY($2)) ORDER BY v.task_id, v.field_id) item"#,
    ),
    (
        "viewTaskOrder",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT v.project_id AS "projectId", v.view_id AS "viewId", v.task_id AS "taskId", v.rank::text
        FROM view_task_order v
        JOIN records t ON t.owner_id = v.owner_id AND t.id = v.task_id AND t.deleted_at IS NULL
        JOIN records r ON r.owner_id = v.owner_id AND r.id = v.view_id AND r.deleted_at IS NULL
        WHERE v.owner_id = $1 AND ($2::uuid[] IS NULL OR v.project_id = ANY($2)) ORDER BY v.view_id, v.rank, v.task_id) item"#,
    ),
    // Only full exports include deleted history. Use native scope where
    // present, otherwise retain the imported path without any deleted text.
    (
        "tombstones",
        r#"SELECT row_to_json(item)::text FROM (
        SELECT r.id, r.kind, (r.revision-r.revision_base)::text AS revision, r.created_at AS "createdAt",
          r.updated_at AS "updatedAt", r.deleted_at AS "deletedAt",
          COALESCE(w.project_id,d.project_id) AS "projectId",
          COALESCE(w.parent_id,d.parent_id) AS "parentId"
        FROM records r
        LEFT JOIN work_items w USING (owner_id,id,kind)
        LEFT JOIN deleted_work_scope d USING (owner_id,id,kind)
        WHERE r.owner_id = $1 AND $2::uuid[] IS NULL AND r.deleted_at IS NOT NULL AND NOT r.retired
          AND r.kind IN ('goal','project','task','subtask')
        ORDER BY r.id) item"#,
    ),
    (
        "activity",
        r#"SELECT json_strip_nulls(row_to_json(item))::text FROM (
        SELECT record_id AS "recordId", kind, (revision-revision_base)::text AS revision, occurred_at AS "occurredAt",
          title, description, icon, color, sort_order AS "sortOrder", goal_link AS "goalLink",
          readme, start_date AS "startDate", end_date AS "endDate", archived, status, progress,
          views, deleted, priority, estimate, tracked_minutes AS "trackedMinutes", fields,
          custom_fields AS "customFields", links, assignees, project, source
        FROM record_activity JOIN
            (SELECT owner_id,id AS record_id,revision_base FROM records WHERE owner_id=$1) offsets
            USING (owner_id,record_id)
        WHERE owner_id = $1 AND (
          $2::uuid[] IS NULL OR record_id = ANY($2)
          OR record_id IN (SELECT goal_id FROM projects WHERE owner_id = $1 AND id = ANY($2))
          OR record_id IN (
            SELECT id FROM work_items JOIN records USING (owner_id, id, kind)
            WHERE owner_id = $1 AND project_id = ANY($2) AND deleted_at IS NULL))
        ORDER BY record_id, record_activity.revision) item"#,
    ),
];

impl PgBackupRepository {
    pub async fn snapshot(
        &self,
        attempt: &BackupAttempt,
        scratch: impl AsyncWrite + Unpin,
    ) -> Result<Snapshot, BoxError> {
        let mut tx = self
            .0
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        sqlx::query("SET LOCAL DateStyle TO 'ISO, YMD'")
            .execute(&mut *tx)
            .await?;
        let mut output = BufWriter::with_capacity(64 * 1024, scratch);
        let mut lengths = Vec::new();
        let mut attachments = Vec::new();
        let mut files = BTreeMap::new();
        // Keep the former in-memory ceiling for the attachment list and one live row.
        let mut available = 16 * 1024 * 1024usize;
        let mut largest = 0;
        let mut remaining = MAX_BACKUP_DATA_BYTES;
        let mut count = 0;
        let mut projects = 0;
        for &(name, sql) in COLLECTIONS {
            if name == "attachments" && !attempt.include_attachments {
                continue;
            }
            let mut sizes = Vec::new();
            let mut rows = sqlx::query(sql)
                .bind(attempt.owner_id)
                .bind(attempt.project_ids.as_deref())
                .fetch(&mut *tx);
            while let Some(row) = rows.try_next().await? {
                count += 1;
                if count > MAX_BACKUP_ROWS {
                    return Err(super::BackupFailure::Records.into());
                }
                if name == "attachments" && attachments.len() >= MAX_BACKUP_ATTACHMENTS {
                    return Err(super::BackupFailure::Files.into());
                }
                let text: &str = row.try_get(0)?;
                remaining = remaining
                    .checked_sub(text.len())
                    .ok_or(super::BackupFailure::Metadata)?;
                if name == "attachments" {
                    available = available
                        .checked_sub(text.len())
                        .ok_or(super::BackupFailure::Metadata)?;
                    if largest > available {
                        return Err(super::BackupFailure::Metadata.into());
                    }
                    files.insert(row.try_get("id")?, row.try_get("file_id")?);
                    attachments.push(text.to_owned());
                } else {
                    largest = largest.max(text.len());
                    if largest > available {
                        return Err(super::BackupFailure::Metadata.into());
                    }
                    output.write_all(text.as_bytes()).await?;
                    sizes.push(u32::try_from(text.len())?);
                }
            }
            if name == "projects" {
                projects = sizes.len();
            }
            lengths.push((name, sizes));
        }
        // A selected project may have disappeared since enqueue. Never
        // publish an incomplete selection or silently broaden the request.
        if let Some(ids) = &attempt.project_ids
            && (ids.is_empty() || projects != ids.len())
        {
            return Err("backup.selection.unavailable".into());
        }
        tx.commit().await?;
        output.flush().await?;
        Ok(Snapshot {
            lengths,
            attachments,
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_truncated_scratch_record_cannot_be_omitted() {
        let snapshot = Snapshot {
            lengths: vec![("goals", vec![2]), ("tasks", vec![3])],
            attachments: vec![],
            files: BTreeMap::new(),
        };
        let mut rows = snapshot.rows(&b"{}{}"[..]);
        assert_eq!(rows.next().unwrap().unwrap(), ("goals", "{}".to_owned()));
        assert!(rows.next().unwrap().is_err());
    }
}
