//! The records of an account as a device keeps them, made from the rows of the planning tables,
//! and back. Only turning encryption on and off needs this.

use milestones_core::domains::sealed::RecordKind;
use milestones_core::{DomainError, DomainResult};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

mod read;
mod write;

pub(crate) use read::read;
pub(crate) use write::write;

/// One record in plaintext.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlainRecord {
    pub kind: RecordKind,
    pub id: Uuid,
    pub content: Value,
}

/// Columns of `record_activity` and the names a history uses.
const ACTIVITY: [(&str, &str); 22] = [
    ("title", "title"),
    ("description", "description"),
    ("icon", "icon"),
    ("color", "color"),
    ("sort_order", "order"),
    ("goal_link", "goalId"),
    ("readme", "readme"),
    ("start_date", "start"),
    ("end_date", "end"),
    ("archived", "archived"),
    ("status", "status"),
    ("progress", "progress"),
    ("views", "views"),
    ("deleted", "deletedAt"),
    ("priority", "priority"),
    ("estimate", "estimate"),
    ("tracked_minutes", "trackedMinutes"),
    ("fields", "fields"),
    ("custom_fields", "customFields"),
    ("links", "links"),
    ("assignees", "assignees"),
    ("project", "projectId"),
];

/// Tells whether anything changed between reading the records and replacing them.
pub(crate) fn fingerprint(records: &[PlainRecord]) -> DomainResult<String> {
    let mut hash = Sha256::new();
    for record in records {
        hash.update(record.kind.as_str());
        hash.update(record.id);
        let content = serde_json::to_vec(&record.content).map_err(broken)?;
        hash.update((content.len() as u64).to_be_bytes());
        hash.update(content);
    }
    Ok(hex::encode(hash.finalize()))
}

fn broken(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("api.sealed.plain.invalid", error)
}

/// `InProgress` for `in_progress`.
fn parse<T: DeserializeOwned>(name: &str) -> DomainResult<T> {
    let mut variant = String::with_capacity(name.len());
    for word in name.split('_') {
        let mut letters = word.chars();
        variant.extend(letters.next().map(|first| first.to_ascii_uppercase()));
        variant.push_str(letters.as_str());
    }
    serde_json::from_value(Value::String(variant)).map_err(broken)
}

/// `in_progress` for `InProgress`.
fn name(value: impl Serialize) -> DomainResult<String> {
    let value = serde_json::to_value(value).map_err(broken)?;
    let variant = value
        .as_str()
        .ok_or_else(|| broken("not a plain variant"))?;
    let mut name = String::with_capacity(variant.len() + 2);
    for letter in variant.chars() {
        if letter.is_ascii_uppercase() && !name.is_empty() {
            name.push('_');
        }
        name.push(letter.to_ascii_lowercase());
    }
    Ok(name)
}

#[cfg(test)]
mod tests;
