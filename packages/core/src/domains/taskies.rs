//! The owner-scoped projection of Milestones records for a Taskies peer.

use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    AppLink, AppLinks, DomainError, DomainResult, PaginatedResult, PaginationOptions, Priority,
};

mod planning;
mod recurrence;
pub use planning::{PlanningEdit, PlanningField};
mod reference;
mod time;
pub use recurrence::RecurrenceSummary;
pub use reference::{Accepted, MAX_PUSH, ReferencePush, Rejected, SyncPage};
pub use time::{TimeEntry, TimeImport};

/// The public change positions and the exact encrypted snapshot that they describe.
#[derive(Default)]
pub struct TaskiesFeed {
    pub spaces: std::collections::BTreeMap<Uuid, (Uuid, i64)>,
    pub records: Vec<(String, Uuid, i64)>,
}

pub const MAX_PULL: u32 = 100;
pub const MAX_SEQUENCE: i64 = (1_i64 << 53) - 1;

#[derive(Debug)]
pub struct PullPage {
    pub cursor: i64,
    pub records: Vec<PullRecord>,
    pub more: bool,
}

#[derive(Debug)]
pub struct PullRecord {
    pub id: Uuid,
    pub kind: Kind,
    pub sequence: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub fields: Option<Fields>,
}

impl PullRecord {
    pub fn data(&self) -> Option<Value> {
        self.fields
            .as_ref()
            .map(|fields| record_data(&self.id, self.created_at, self.updated_at, fields))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Project,
    Task,
    Label,
}

#[derive(Debug)]
pub enum Fields {
    Project {
        title: String,
        archived: bool,
    },
    Task {
        project: Uuid,
        parent: Option<Uuid>,
        title: String,
        notes: String,
        start: Option<String>,
        due: Option<String>,
        priority: Priority,
        completed_at: Option<i64>,
        order: i64,
        labels: Vec<Uuid>,
        links: AppLinks,
    },
    Label {
        name: String,
        project: Option<Uuid>,
        links: AppLinks,
    },
}

pub fn cursor(value: i64) -> DomainResult<i64> {
    if (0..=MAX_SEQUENCE).contains(&value) {
        Ok(value)
    } else {
        Err(DomainError::validation(
            "Use a nonnegative JavaScript-safe sync cursor.",
        ))
    }
}

#[derive(Debug)]
pub struct PairedTaskCreate {
    pub id: Uuid,
    pub project: Uuid,
    pub title: String,
    pub reference: AppLink,
}

pub struct PairedLabel {
    pub label: Uuid,
    pub base: i64,
    pub task: Uuid,
    pub task_base: i64,
    pub task_reference: AppLink,
    pub label_reference: AppLink,
    pub linked: bool,
    pub assign_project: Option<Uuid>,
}

/// A task or subtask that a Taskies device keeps in step.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkedTask {
    pub task: Uuid,
    pub parent: Option<Uuid>,
    pub title: String,
    pub revision: i64,
    pub server: String,
    pub remote: String,
    /// When Milestones last accepted a change from Taskies.
    pub accepted_at: Option<jiff::Timestamp>,
}

/// What a linked Taskies server told about a task, shown beside its links.
#[async_trait]
pub trait TaskiesDetails: Send + Sync {
    async fn linked(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LinkedTask>>;

    async fn time_links(&self, owner: Uuid, task: Uuid)
    -> DomainResult<Vec<(String, String, i32)>>;

    async fn time_entries(
        &self,
        owner: Uuid,
        task: Uuid,
        reference: &AppLink,
    ) -> DomainResult<Vec<TimeEntry>>;

    async fn last_changes(
        &self,
        owner: Uuid,
        task: Uuid,
        revision: i64,
    ) -> DomainResult<Vec<(String, String, jiff::Timestamp)>>;

    async fn recurrence_summaries(
        &self,
        owner: Uuid,
        task: Uuid,
    ) -> DomainResult<Vec<(String, String, RecurrenceSummary)>>;
}

#[async_trait]
pub trait TaskiesRepository: Send + Sync {
    async fn pair_label(&self, owner: Uuid, edit: PairedLabel) -> DomainResult<Accepted>;

    async fn import_time(&self, owner: Uuid, input: TimeImport) -> DomainResult<Accepted>;

    async fn paired_deletion_state(
        &self,
        owner: Uuid,
        task: Uuid,
        reference: &AppLink,
    ) -> DomainResult<PullPage>;

    async fn create_task(&self, owner: Uuid, request: PairedTaskCreate) -> DomainResult<Accepted>;

    async fn pull(&self, owner: Uuid, after: i64) -> DomainResult<PullPage>;

    async fn pull_labels(&self, owner: Uuid, after: i64, project: Uuid) -> DomainResult<PullPage>;

    async fn pull_task(&self, owner: Uuid, after: i64, task: Uuid) -> DomainResult<PullPage>;

    async fn pull_project(
        &self,
        owner: Uuid,
        after: i64,
        project: Uuid,
        task: Option<Uuid>,
    ) -> DomainResult<PullPage>;

    async fn push_references(
        &self,
        owner: Uuid,
        after: i64,
        push: Vec<ReferencePush>,
        task: Option<Uuid>,
    ) -> DomainResult<SyncPage>;
}

fn record_data(id: &Uuid, created_at: i64, updated_at: i64, fields: &Fields) -> Value {
    let id = id.to_string();
    match fields {
        Fields::Project { title, archived } => json!({
            "id": id, "name": title, "parentId": null, "color": "", "inbox": false, "archived": archived,
            "order": 0, "createdAt": created_at, "updatedAt": updated_at
        }),
        Fields::Label {
            name,
            project,
            links,
        } => json!({
            "id": id, "name": name, "color": "", "order": 0, "projectId": project,
            "links": links.as_slice().iter().map(|link| json!({
                "app": link.app().as_str(), "server": link.server(), "id": link.id()
            })).collect::<Vec<_>>(),
            "createdAt": created_at, "updatedAt": updated_at
        }),
        Fields::Task {
            project,
            parent,
            title,
            notes,
            start,
            due,
            priority,
            completed_at,
            order,
            labels,
            links,
        } => {
            let priority = match priority {
                Priority::Urgent => 1,
                Priority::High => 2,
                Priority::Medium => 3,
                Priority::Low => 4,
            };
            let links: Vec<_> = links
                .as_slice()
                .iter()
                .map(|link| {
                    json!({
                        "app": link.app().as_str(), "server": link.server(), "id": link.id()
                    })
                })
                .collect();
            json!({
                "id": id, "projectId": project.to_string(), "parentId": parent.as_ref().map(Uuid::to_string), "sectionId": null,
                "title": title, "notes": notes, "start": day(start.as_deref()), "due": day(due.as_deref()),
                "priority": priority, "completedAt": completed_at, "order": order, "labels": labels.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                "createdAt": created_at, "updatedAt": updated_at, "links": links
            })
        }
    }
}

fn day(date: Option<&str>) -> Option<Value> {
    date.map(|date| json!({ "date": date, "time": null }))
}
