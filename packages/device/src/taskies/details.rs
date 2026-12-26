//! Only the owner's key can open the references and their imported details.

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::taskies::{LinkedTask, RecurrenceSummary, TaskiesDetails, TimeEntry};
use milestones_core::{
    AppLink, AppLinks, DomainError, DomainResult, LinkApp, PaginatedResult, PaginationOptions,
    WorkScope,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::{Data, Store, page};

#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct PrivateLinks {
    pub links: AppLinks,
    details: Vec<Details>,
}

impl From<AppLinks> for PrivateLinks {
    fn from(links: AppLinks) -> Self {
        Self {
            links,
            ..Self::default()
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Details {
    pub link: AppLink,
    pub accepted: Option<Timestamp>,
    pub recurrence: Option<RecurrenceSummary>,
    pub time: Option<ImportedTime>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ImportedTime {
    pub owner: Uuid,
    pub created: i64,
    pub generation: i64,
    pub entries: Vec<TimeEntry>,
}

impl Data {
    pub fn replace_links(&mut self, id: Uuid, links: AppLinks) {
        if let Some(private) = self.work_links.edit(id) {
            private
                .details
                .retain(|entry| links.as_slice().contains(&entry.link));
            private.links = links;
        } else {
            self.work_links.set(id, links.into());
        }
    }

    pub fn taskies_detail(&mut self, id: Uuid, link: &AppLink) -> DomainResult<&mut Details> {
        let private = self
            .work_links
            .edit(id)
            .filter(|row| row.links.as_slice().contains(link))
            .ok_or_else(milestones_core::stale)?;
        let index = private
            .details
            .iter()
            .position(|entry| &entry.link == link)
            .unwrap_or_else(|| {
                private.details.push(Details {
                    link: link.clone(),
                    accepted: None,
                    time: None,
                    recurrence: None,
                });
                private.details.len() - 1
            });
        Ok(&mut private.details[index])
    }

    pub(crate) fn details(&self, owner: Uuid, task: Uuid) -> impl Iterator<Item = &Details> {
        self.work
            .get(task)
            .and_then(|row| {
                self.live_work(
                    owner,
                    WorkScope {
                        parent: row.parent,
                        item_id: task,
                    },
                )
            })
            .and_then(|_| self.work_links.get(task))
            .into_iter()
            .flat_map(|row| {
                row.links
                    .as_slice()
                    .iter()
                    .filter_map(|link| row.details.iter().find(|entry| entry.link == *link))
            })
    }
}

#[async_trait]
impl TaskiesDetails for Store {
    async fn linked(
        &self,
        owner: Uuid,
        project: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LinkedTask>> {
        self.read(|data| {
            let mut rows = Vec::new();
            for row in data
                .work
                .values()
                .filter(|row| row.parent.project_id() == project)
            {
                if data
                    .live_work(
                        owner,
                        WorkScope {
                            parent: row.parent,
                            item_id: row.id(),
                        },
                    )
                    .is_none()
                {
                    continue;
                }
                let Some(private) = data.work_links.get(row.id()) else {
                    continue;
                };
                for link in private
                    .links
                    .as_slice()
                    .iter()
                    .filter(|link| link.app() == LinkApp::Taskies)
                {
                    let accepted_at = private
                        .details
                        .iter()
                        .find(|entry| entry.link == *link)
                        .and_then(|entry| entry.accepted);
                    rows.push((row, link, accepted_at));
                }
            }
            Ok(page(rows, options, |(row, link, accepted_at)| LinkedTask {
                task: row.id(),
                parent: row.parent.task_id(),
                title: row.item.fields().title.clone(),
                revision: row.record().revision(),
                server: link.server().to_owned(),
                remote: link.id().to_owned(),
                accepted_at,
            }))
        })
    }

    async fn time_links(
        &self,
        owner: Uuid,
        task: Uuid,
    ) -> DomainResult<Vec<(String, String, i32)>> {
        Ok(self.read(|data| {
            data.details(owner, task)
                .filter_map(|entry| {
                    let time = entry.time.as_ref()?;
                    Some((
                        entry.link.server().to_owned(),
                        entry.link.id().to_owned(),
                        i32::try_from(time.entries.len()).ok()?,
                    ))
                })
                .collect()
        }))
    }

    async fn time_entries(
        &self,
        owner: Uuid,
        task: Uuid,
        reference: &AppLink,
    ) -> DomainResult<Vec<TimeEntry>> {
        self.read(|data| {
            data.details(owner, task)
                .find(|entry| &entry.link == reference)
                .and_then(|entry| entry.time.as_ref())
                .map(|time| time.entries.clone())
                .ok_or_else(|| DomainError::not_found("Taskies time", task.to_string()))
        })
    }

    async fn last_changes(
        &self,
        owner: Uuid,
        task: Uuid,
        revision: i64,
    ) -> DomainResult<Vec<(String, String, Timestamp)>> {
        self.read(|data| {
            if data
                .work
                .get(task)
                .is_none_or(|row| row.record().revision() != revision)
            {
                return Ok(Vec::new());
            }
            Ok(data
                .details(owner, task)
                .filter_map(|entry| {
                    Some((
                        entry.link.server().to_owned(),
                        entry.link.id().to_owned(),
                        entry.accepted?,
                    ))
                })
                .collect())
        })
    }

    async fn recurrence_summaries(
        &self,
        owner: Uuid,
        task: Uuid,
    ) -> DomainResult<Vec<(String, String, RecurrenceSummary)>> {
        Ok(self.read(|data| {
            if data.work_links.get(task).is_some_and(|private| {
                private
                    .links
                    .as_slice()
                    .iter()
                    .any(|link| link.app() == LinkApp::Habits)
            }) {
                return Vec::new();
            }
            data.details(owner, task)
                .filter_map(|entry| {
                    Some((
                        entry.link.server().to_owned(),
                        entry.link.id().to_owned(),
                        entry.recurrence.clone()?,
                    ))
                })
                .collect()
        }))
    }
}
