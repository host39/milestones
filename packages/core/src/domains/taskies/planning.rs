use jiff::civil::Date;
use serde_json::Value;

use crate::domains::taskies::{Fields, PullRecord, ReferencePush};
use crate::{AppLink, LinkApp, Priority, Schedule};

#[derive(Clone, Copy, Debug)]
pub enum PlanningField {
    Schedule,
    Priority,
}

#[derive(Clone, Copy, Debug)]
pub enum PlanningEdit {
    Schedule(Schedule),
    Priority(Priority),
}

impl ReferencePush {
    pub fn planning(&self, current: &PullRecord) -> Option<(PlanningEdit, &AppLink)> {
        let (reference, field) = self.planning_for.as_ref()?;
        let Some(Fields::Task {
            links, priority, ..
        }) = &current.fields
        else {
            return None;
        };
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
        let mut original = current.data()?.as_object()?.clone();
        let edit = match field {
            PlanningField::Schedule => {
                let start = desired.remove("start")?;
                let due = desired.remove("due")?;
                let original_start = original.remove("start")?;
                let original_due = original.remove("due")?;
                if original_start == start && original_due == due {
                    return None;
                }
                PlanningEdit::Schedule(Schedule::new(date(&start)?, date(&due)?).ok()?)
            }
            PlanningField::Priority => {
                let next = match desired.remove("priority")?.as_u64()? {
                    1 => Priority::Urgent,
                    2 => Priority::High,
                    3 => Priority::Medium,
                    _ => return None,
                };
                if *priority == Priority::Low || *priority == next {
                    return None;
                }
                original.remove("priority")?;
                PlanningEdit::Priority(next)
            }
        };
        (original == desired).then_some((edit, reference))
    }
}

fn date(value: &Value) -> Option<Option<Date>> {
    if value.is_null() {
        return Some(None);
    }
    let parts = value.as_object()?;
    if parts.len() != 2 || !parts.get("time")?.is_null() {
        return None;
    }
    let value = parts.get("date")?.as_str()?;
    let parsed = value.parse::<Date>().ok()?;
    (parsed.to_string() == value).then_some(Some(parsed))
}
