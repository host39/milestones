use milestones_core::{
    Activity, ActivityAction, DomainError, DomainResult, PaginatedResult, PaginationOptions, Record,
};
use uuid::Uuid;

use crate::rows::{Concerned, Event};
use crate::store::{Data, page};

const DELETED: &str = "deletedAt";

/// Every field a history can name, in the order it lists them.
const FIELDS: [&str; 22] = [
    "title",
    "description",
    "icon",
    "color",
    "order",
    "goalId",
    "readme",
    "start",
    "end",
    "archived",
    "status",
    "progress",
    "views",
    "fields",
    "customFields",
    "links",
    "assignees",
    "projectId",
    "priority",
    "estimate",
    "trackedMinutes",
    DELETED,
];

impl Data {
    /// Adds the revision that `record` now has to its history.
    pub fn log(&mut self, record: &Record, actor: Uuid, fields: &[&'static str]) {
        self.log_concerning(record, actor, fields, Concerned::default());
    }

    pub fn log_concerning(
        &mut self,
        record: &Record,
        actor: Uuid,
        fields: &[&'static str],
        concerned: Concerned,
    ) {
        self.events.set(
            milestones_core::clock::identifier(),
            Event {
                record: record.id(),
                revision: record.revision(),
                actor,
                at: record.updated_at(),
                source: None,
                fields: fields.iter().map(|&field| field.to_owned()).collect(),
                concerned,
            },
        );
    }

    pub fn log_deleted(&mut self, record: &Record, actor: Uuid) {
        self.log(record, actor, &[DELETED]);
    }

    /// Also answers for a deleted record.
    pub fn history(
        &self,
        record: Option<&Record>,
        owner: Uuid,
        kind: &'static str,
        id: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        record
            .filter(|record| record.owner() == owner)
            .ok_or_else(|| DomainError::not_found(kind, id.to_string()))?;
        let mut events: Vec<&Event> = self
            .events
            .values()
            .filter(|event| event.record == id)
            .collect();
        events.sort_by_key(|event| event.revision);
        Ok(page(events, options, activity))
    }
}

fn activity(event: &Event) -> Activity {
    let changed_fields: Vec<&'static str> = FIELDS
        .into_iter()
        .filter(|name| event.fields.iter().any(|field| field == name))
        .collect();
    Activity {
        revision: event.revision,
        user_id: event.actor,
        source: event.source,
        occurred_at: event.at,
        action: if changed_fields.contains(&DELETED) {
            ActivityAction::Deleted
        } else if event.revision == 1 {
            ActivityAction::Created
        } else {
            ActivityAction::Updated
        },
        changed_fields,
    }
}
