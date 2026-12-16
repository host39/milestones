use std::sync::Arc;

use jiff::civil::Date;
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    DomainError, DomainResult, Edit, Estimate, PaginatedResult, PaginationOptions, Priority,
    Progress, Record, Schedule, TaskDetails, TaskStatus, WorkFields, WorkHeader, WorkParent,
    WorkRepository,
};

/// Omitted fields are retained. Some(None) clears an optional value.
#[derive(Default)]
pub struct WorkPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<Priority>,
    pub order: Option<u32>,
    pub estimate: Option<Option<Estimate>>,
    pub tracked_minutes: Option<Option<u32>>,
    pub start: Option<Option<Date>>,
    pub end: Option<Option<Date>>,
    pub status: Option<TaskStatus>,
}

impl WorkPatch {
    fn merge(self, current: &WorkFields) -> DomainResult<WorkFields> {
        let details = &current.details;
        Ok(WorkFields {
            title: self.title.unwrap_or_else(|| current.title.clone()),
            order: self.order.unwrap_or(current.order),
            details: TaskDetails {
                description: self
                    .description
                    .unwrap_or_else(|| details.description.clone()),
                priority: self.priority.unwrap_or(details.priority),
                estimate: self.estimate.unwrap_or(details.estimate),
                tracked_minutes: self.tracked_minutes.unwrap_or(details.tracked_minutes),
                schedule: Schedule::new(
                    self.start.unwrap_or(details.schedule.start()),
                    self.end.unwrap_or(details.schedule.end()),
                )?,
            },
        })
    }
}

pub struct WorkService {
    work: Arc<dyn WorkRepository>,
}

impl WorkService {
    pub fn new(work: Arc<dyn WorkRepository>) -> Self {
        Self { work }
    }

    pub async fn create(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        client_id: Option<Uuid>,
        fields: WorkFields,
    ) -> DomainResult<WorkHeader> {
        let edit = normalized(parent_edit)?;
        let record = Record::new(edit.owner, client_id, edit.at)?;
        let item = WorkHeader::new(record, fields)?;
        self.work.create(parent, edit, &item).await?;
        Ok(item)
    }

    pub async fn get(&self, owner: Uuid, parent: WorkParent, id: Uuid) -> DomainResult<WorkHeader> {
        self.work
            .get(owner, parent, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Work item", id.to_string()))
    }

    pub async fn list(
        &self,
        owner: Uuid,
        parent: WorkParent,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>> {
        self.work.list(owner, parent, page).await
    }

    pub async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress> {
        self.work.progress(owner, parent).await
    }

    pub async fn update(
        &self,
        parent: WorkParent,
        edit: Edit,
        patch: WorkPatch,
    ) -> DomainResult<WorkHeader> {
        let edit = normalized(edit)?;
        let mut item = self.get(edit.owner, parent, edit.id).await?;
        item.record().checked(edit, false)?;
        let status = patch.status.unwrap_or(item.status());
        let fields = patch.merge(item.fields())?;
        item.update(edit, fields, status)?;
        if item.record().revision() != edit.expected_revision {
            self.work.save(parent, edit, &item).await?;
        }
        Ok(item)
    }

    pub async fn delete(&self, parent: WorkParent, edit: Edit) -> DomainResult<()> {
        let edit = normalized(edit)?;
        let mut item = self.get(edit.owner, parent, edit.id).await?;
        item.delete(edit)?;
        self.work.save(parent, edit, &item).await
    }
}

fn normalized(edit: Edit) -> DomainResult<Edit> {
    Ok(Edit {
        at: instant(edit.at)?,
        ..edit
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::civil::date;

    #[test]
    fn patches_validate_retained_dates_and_distinguish_zero_from_unset() -> DomainResult<()> {
        let start = date(2028, 2, 29);
        let end = date(2028, 3, 1);
        let current = WorkFields {
            title: "Plant".into(),
            order: 7,
            details: TaskDetails {
                priority: Priority::High,
                estimate: Some(Estimate::new(2.5)?),
                tracked_minutes: Some(20),
                schedule: Schedule::new(Some(start), Some(end))?,
                ..Default::default()
            },
        };
        let invalid = WorkPatch {
            start: Some(Some(date(2028, 3, 2))),
            ..Default::default()
        };
        assert!(invalid.merge(&current).is_err());
        let patch = WorkPatch {
            start: Some(None),
            estimate: Some(None),
            tracked_minutes: Some(Some(0)),
            ..Default::default()
        };
        let merged = patch.merge(&current)?;
        assert_eq!(merged.title, current.title);
        assert_eq!(merged.order, current.order);
        assert_eq!(merged.details.priority, Priority::High);
        assert_eq!(merged.details.schedule, Schedule::new(None, Some(end))?);
        assert_eq!(merged.details.estimate, None);
        assert_eq!(merged.details.tracked_minutes, Some(0));
        Ok(())
    }
}
