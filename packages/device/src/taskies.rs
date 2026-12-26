//! The owner-scoped Taskies projection of an open account.

use milestones_core::domains::taskies::{Fields, Kind, MAX_PULL, PullPage, PullRecord};
use milestones_core::{DomainError, DomainResult, LabelScope, Record, TaskStatus};
use uuid::Uuid;

use crate::store::{Data, Store, is_live};

#[derive(Clone, Copy)]
pub enum TaskiesScope {
    Account,
    Project(Uuid, Option<Uuid>),
    Task(Uuid),
    Labels(Uuid),
}

impl Store {
    /// `positions` are public sync cursors of encrypted records. Each row, owner and scope is
    /// checked against the decrypted snapshot before anything can go to the peer.
    pub fn taskies_page(
        &self,
        owner: Uuid,
        scope: TaskiesScope,
        after: i64,
        positions: &[(String, Uuid, i64)],
    ) -> DomainResult<PullPage> {
        self.read(|data| {
            if let TaskiesScope::Project(id, _) | TaskiesScope::Labels(id) = scope {
                let active = data.projects.get(id).is_some_and(|p| {
                    is_live(p.header.record(), owner) && !p.header.fields().archived
                });
                if !active {
                    return Err(DomainError::not_found(
                        "Active Milestones project",
                        id.to_string(),
                    ));
                }
            }
            let limit = match scope {
                TaskiesScope::Task(_) | TaskiesScope::Project(_, Some(_)) => 1,
                _ => MAX_PULL as usize,
            };
            let mut rows: Vec<_> = positions
                .iter()
                .filter_map(|(kind, id, seq)| row(data, owner, scope, kind, *id, *seq))
                .take(limit + 1)
                .collect();
            let more = rows.len() > limit;
            rows.truncate(limit);
            let cursor = rows.last().map_or(after, |record| record.sequence);
            Ok(PullPage {
                cursor,
                records: rows,
                more,
            })
        })
    }
}

fn row(
    data: &Data,
    owner: Uuid,
    scope: TaskiesScope,
    kind: &str,
    id: Uuid,
    seq: i64,
) -> Option<PullRecord> {
    let (record, kind, fields) = match kind {
        "project"
            if matches!(
                scope,
                TaskiesScope::Account | TaskiesScope::Project(_, None)
            ) =>
        {
            if matches!(scope, TaskiesScope::Project(project, _) if project != id) {
                return None;
            }
            let project = &data.projects.get(id)?.header;
            (
                project.record(),
                Kind::Project,
                Fields::Project {
                    title: project.fields().title.clone(),
                    archived: project.fields().archived,
                },
            )
        }
        "work" => {
            let row = data.work.get(id)?;
            let project = row.parent.project_id();
            let wanted = match scope {
                TaskiesScope::Account => true,
                TaskiesScope::Task(task) => task == id,
                TaskiesScope::Project(target, task) => {
                    target == project && task.is_none_or(|task| task == id)
                }
                TaskiesScope::Labels(_) => false,
            };
            if !wanted {
                return None;
            }
            let task = &row.item;
            let fields = task.fields();
            let schedule = fields.details.schedule;
            let labels = data
                .assignments
                .values()
                .filter(|item| item.scope().item_id == id && is_live(item.record(), owner))
                .map(|item| item.label_id())
                .collect();
            (
                task.record(),
                Kind::Task,
                Fields::Task {
                    project,
                    parent: row.parent.task_id(),
                    title: fields.title.clone(),
                    notes: fields.details.description.clone(),
                    start: schedule.start().map(|day| day.to_string()),
                    due: schedule.end().map(|day| day.to_string()),
                    priority: fields.details.priority,
                    completed_at: (task.status() == TaskStatus::Done)
                        .then(|| task.record().updated_at().as_microsecond()),
                    order: i64::from(fields.order),
                    labels,
                    links: row.links.clone(),
                },
            )
        }
        "label" => {
            let label = data.labels.get(id)?;
            let project = match label.scope() {
                LabelScope::Shared => None,
                LabelScope::Project(id) => Some(id),
            };
            if !matches!(scope, TaskiesScope::Account)
                && !matches!(scope, TaskiesScope::Labels(id) if project.is_none_or(|project| id == project))
            {
                return None;
            }
            (
                label.record(),
                Kind::Label,
                Fields::Label {
                    name: label.name().to_owned(),
                    project,
                    links: label.links().clone(),
                },
            )
        }
        _ => return None,
    };
    (record.owner() == owner).then(|| project_row(record, kind, fields, seq))
}

fn project_row(record: &Record, kind: Kind, fields: Fields, sequence: i64) -> PullRecord {
    PullRecord {
        id: record.id(),
        kind,
        sequence,
        created_at: record.created_at().as_microsecond(),
        updated_at: record.updated_at().as_microsecond(),
        fields: (!record.is_deleted()).then_some(fields),
    }
}
