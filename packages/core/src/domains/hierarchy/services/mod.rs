use jiff::Timestamp;

use crate::{DomainError, DomainResult};

mod attachment_service;
mod copy_service;
mod dependency_service;
mod field_service;
mod goal_service;
mod label_service;
mod project_service;
mod search_service;
mod view_service;
mod work_service;

pub use crate::domains::hierarchy::services::attachment_service::AttachmentService;
pub use crate::domains::hierarchy::services::copy_service::{
    CopyPlan, MAX_COPIED_TASKS, ProjectCopy,
};
pub use crate::domains::hierarchy::services::dependency_service::DependencyService;
pub use crate::domains::hierarchy::services::field_service::FieldService;
pub use crate::domains::hierarchy::services::goal_service::{GoalPatch, GoalService};
pub use crate::domains::hierarchy::services::label_service::{LabelPatch, LabelService};
pub use crate::domains::hierarchy::services::project_service::{ProjectPatch, ProjectService};
pub use crate::domains::hierarchy::services::search_service::SearchService;
pub use crate::domains::hierarchy::services::view_service::ViewService;
pub use crate::domains::hierarchy::services::work_service::{
    MAX_ASSIGNEES, TaskBatch, WorkPatch, WorkService, require_active,
};

/// The decoded UTF-8 bytes allowed in a planning text field.
pub const MAX_PLANNING_TEXT_BYTES: usize = 64 * 1024;

/// Check user input before filling in omitted fields. Restoring a record or
/// editing a different field must preserve older text even when it is larger.
fn input_text(field: &str, value: Option<&str>) -> DomainResult<()> {
    if value.is_some_and(|text| text.len() > MAX_PLANNING_TEXT_BYTES) {
        return Err(DomainError::validation("Use at most 64 KiB of UTF-8 text.").with_field(field));
    }
    Ok(())
}

/// Keep returned entities and subsequent reads identical at the stores' microsecond precision.
fn instant(at: Timestamp) -> DomainResult<Timestamp> {
    Timestamp::from_microsecond(at.as_microsecond())
        .map_err(|error| DomainError::internal("hierarchy.timestamp.invalid", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planning_text_counts_utf8_bytes() {
        let mut text = "é".repeat(32 * 1024);
        assert!(input_text("description", Some(&text)).is_ok());
        text.push('!');
        assert!(input_text("description", Some(&text)).is_err());
    }

    #[test]
    fn timestamps_round_trip_before_and_after_the_epoch() -> DomainResult<()> {
        for at in [Timestamp::MIN, Timestamp::UNIX_EPOCH, Timestamp::MAX] {
            let normalized = instant(at)?;
            assert_eq!(normalized.as_microsecond(), at.as_microsecond());
            assert_eq!(instant(normalized)?, normalized);
        }
        let before = Timestamp::from_nanosecond(-1_234_567).expect("valid timestamp");
        assert_eq!(instant(before)?.as_nanosecond(), -1_234_000);
        Ok(())
    }
}
