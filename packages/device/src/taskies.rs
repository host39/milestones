//! The owner-scoped Taskies projection of an open account.

use std::collections::BTreeMap;

use milestones_core::domains::taskies::{
    Accepted, Fields, Kind, MAX_PULL, PullPage, PullRecord, Rejected, SyncPage, TaskiesFeed, cursor,
};
use milestones_core::{AppLink, DomainResult, LabelScope, LinkApp, TaskStatus, stale};
use uuid::Uuid;

use crate::store::{Data, Store, is_live};

mod details;
mod write;

#[cfg(test)]
mod tests;

pub(crate) use crate::taskies::details::PrivateLinks;
pub use crate::taskies::write::TaskiesChange;

#[derive(Clone, Copy)]
pub enum TaskiesScope {
    Account,
    Project(Uuid, Option<Uuid>),
    Task(Uuid),
    Labels(Uuid),
}

pub struct TaskiesOutcome {
    scope: Option<TaskiesScope>,
    accepted: Vec<Uuid>,
    rejected: Vec<Rejected>,
    label: bool,
}

impl TaskiesOutcome {
    pub fn accepted_kind(&self) -> &'static str {
        if self.label { "labels" } else { "tasks" }
    }
}

type Positions<'a> = BTreeMap<(&'a str, Uuid), i64>;

impl Data {
    /// An assignment changes the projected task, even if the task itself did not change.
    fn positions<'a>(&self, owner: Uuid, feed: &'a TaskiesFeed) -> Positions<'a> {
        let mut positions = Positions::new();
        for (kind, id, seq) in &feed.records {
            let key = if kind == "label_assignment" {
                let Some(item) = self
                    .assignments
                    .get(*id)
                    .filter(|item| item.record().owner() == owner)
                else {
                    continue;
                };
                ("work", item.scope().item_id)
            } else {
                (kind.as_str(), *id)
            };
            let current = positions.entry(key).or_default();
            *current = (*current).max(*seq);
        }
        positions
    }

    fn eligible_deletion(&self, owner: Uuid, task: Uuid, reference: &AppLink) -> bool {
        let Some(row) = self.work.get(task) else {
            return false;
        };
        let deleted = row.record().deleted_at();
        row.record().owner() == owner
            && self.parent(owner, row.parent).is_ok()
            && self.active_project(owner, row.parent.project_id()).is_ok()
            && self.paired(task, reference)
            && !self.work.values().any(|child| {
                child.record().owner() == owner
                    && child.parent.task_id() == Some(task)
                    && (child.is_live()
                        || deleted.is_some_and(|at| child.record().deleted_at() >= Some(at)))
            })
    }

    fn paired(&self, id: Uuid, reference: &AppLink) -> bool {
        self.work_links.get(id).is_some_and(|row| {
            let links = row.links.as_slice();
            reference.app() == LinkApp::Taskies
                && links.contains(reference)
                && !links.iter().any(|link| link.app() == LinkApp::Habits)
        })
    }
}

impl Store {
    pub fn taskies_response(
        &self,
        owner: Uuid,
        after: i64,
        feed: &TaskiesFeed,
        outcome: TaskiesOutcome,
    ) -> DomainResult<SyncPage> {
        self.read(|data| {
            let mut positions = data.positions(owner, feed);
            let mut accepted = Vec::new();
            for id in outcome.accepted {
                let kind = if outcome.label { "label" } else { "work" };
                let sequence = cursor(positions.remove(&(kind, id)).ok_or_else(stale)?)?;
                // Project the same open store that produced the encrypted write. The
                // caller already checked the feed histories and positions against it.
                let committed = if feed.committed == Some((id, sequence))
                    && matches!(outcome.scope, Some(TaskiesScope::Task(task)) if task == id)
                    && outcome.rejected.is_empty()
                    && !outcome.label
                {
                    row(data, owner, TaskiesScope::Task(id), kind, id, sequence)
                        .filter(|record| record.fields.is_some())
                        .map(Box::new)
                } else {
                    None
                };
                accepted.push(Accepted {
                    id,
                    sequence,
                    committed,
                });
            }
            accepted.sort_by_key(|row| row.sequence);
            let mut page = PullPage {
                cursor: after,
                records: Vec::new(),
                more: false,
            };
            if let Some(scope) = outcome.scope {
                if let TaskiesScope::Project(id, _) | TaskiesScope::Labels(id) = scope {
                    data.active_project(owner, id)?;
                }
                let mut ordered: Vec<_> = positions
                    .into_iter()
                    .filter(|(_, seq)| *seq > after)
                    .collect();
                ordered.sort_by_key(|(_, seq)| *seq);
                let mut rows = ordered
                    .into_iter()
                    .filter_map(|((kind, id), seq)| row(data, owner, scope, kind, id, seq));
                page.records = rows.by_ref().take(MAX_PULL as usize).collect();
                page.more = rows.next().is_some();
                if let Some(last) = page.records.last() {
                    page.cursor = cursor(last.sequence)?;
                }
            }
            if !page.more
                && let Some(last) = accepted.last()
            {
                page.cursor = page.cursor.max(last.sequence);
            }
            Ok(SyncPage {
                page,
                accepted,
                rejected: outcome.rejected,
            })
        })
    }

    pub fn taskies_read(
        &self,
        owner: Uuid,
        scope: TaskiesScope,
        deletion: Option<&AppLink>,
    ) -> TaskiesOutcome {
        let include = match (scope, deletion) {
            (TaskiesScope::Task(task), Some(link)) => {
                self.read(|data| data.eligible_deletion(owner, task, link))
            }
            (_, None) => true,
            _ => false,
        };
        TaskiesOutcome {
            scope: include.then_some(scope),
            accepted: Vec::new(),
            rejected: Vec::new(),
            label: false,
        }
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
    let mut assignment_time = None;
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
            let mut labels = Vec::new();
            for item in data.assignments.values().filter(|item| {
                item.record().owner() == owner
                    && item.scope().item_id == id
                    && item.scope().parent == row.parent
            }) {
                assignment_time =
                    assignment_time.max(Some(item.record().updated_at().as_millisecond()));
                let label = data.labels.get(item.label_id());
                if !item.record().is_deleted()
                    && label.is_some_and(|label| is_live(label.record(), owner))
                {
                    labels.push(item.label_id());
                }
            }
            labels.sort_unstable();
            labels.dedup();
            let completed_at = (task.status() == TaskStatus::Done).then(|| {
                data.events
                    .values()
                    .filter(|event| {
                        event.record == id && event.fields.iter().any(|field| field == "status")
                    })
                    .map(|event| event.at)
                    .max()
                    .unwrap_or(task.record().created_at())
                    .as_millisecond()
            });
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
                    completed_at,
                    order: i64::from(fields.order),
                    labels,
                    links: data.links_of(id),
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
                && !matches!(scope, TaskiesScope::Labels(id) if !label.record().is_deleted() && project.is_none_or(|project| id == project))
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
    (record.owner() == owner).then(|| PullRecord {
        id: record.id(),
        kind,
        sequence: seq,
        created_at: record.created_at().as_millisecond(),
        updated_at: record
            .updated_at()
            .as_millisecond()
            .max(assignment_time.unwrap_or(i64::MIN)),
        fields: (!record.is_deleted()).then_some(fields),
    })
}
