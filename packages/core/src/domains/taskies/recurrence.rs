use jiff::{Timestamp, civil::Date};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AppLink, LinkApp,
    domains::taskies::{Fields, PullRecord, ReferencePush},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecurrenceSummary {
    pub id: Uuid,
    pub version: u32,
    pub next_occurrence: Option<Date>,
    pub last_completed_at: Option<i64>,
    pub total: u32,
}

impl ReferencePush {
    pub fn recurrence<'a>(
        &'a self,
        current: &PullRecord,
    ) -> Option<(&'a AppLink, RecurrenceSummary)> {
        let Some(Fields::Task { links, .. }) = &current.fields else {
            return None;
        };
        let reference = self.completion_for.as_ref()?;
        if reference.app() != LinkApp::Taskies
            || !links.as_slice().contains(reference)
            || links
                .as_slice()
                .iter()
                .any(|link| link.app() == LinkApp::Habits)
        {
            return None;
        }
        let mut desired = self.data.as_object()?.clone();
        let summary: RecurrenceSummary =
            serde_json::from_value(desired.remove("recurrenceSummary")?).ok()?;
        if summary.version == 0
            || summary.total > summary.version
            || (summary.total == 0) != summary.last_completed_at.is_none()
            || summary
                .last_completed_at
                .is_some_and(|time| time < 0 || Timestamp::from_millisecond(time).is_err())
            || summary.next_occurrence.is_some_and(|date| date.year() < 1)
            || serde_json::Value::Object(desired) != current.data()?
        {
            return None;
        }
        Some((reference, summary))
    }
}
