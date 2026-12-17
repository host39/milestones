//! Match each deleted identity to a terminal activity flag. Deleted IDs
//! never enter the live reference index, even during full-account preview.
use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;
use serde_json::Value;
use uuid::Uuid;

use crate::backup::data::id;
use crate::backup::fields::FieldIndex;

type Row = BTreeMap<String, Value>;

struct Deleted {
    kind: &'static str,
    project: Option<Uuid>,
    parent: Option<Uuid>,
    revision: i64,
    at: Timestamp,
    matched: bool,
}

#[derive(Default)]
pub(super) struct Tombstones(HashMap<Uuid, Deleted>);

impl Tombstones {
    pub(super) fn record(&mut self, name: &str, row: &Row) -> Option<()> {
        if name == "tombstones" {
            let project = row["projectId"].as_str().and_then(id);
            let parent = row["parentId"].as_str().and_then(id);
            let kind = match (row["kind"].as_str()?, project, parent) {
                ("goal", None, None) => "goal",
                ("project", None, None) => "project",
                ("task", Some(_), None) => "task",
                ("subtask", Some(_), Some(_)) => "subtask",
                _ => return None,
            };
            let revision = row["revision"].as_str()?.parse::<i64>().ok()?;
            let at = row["deletedAt"].as_str()?.parse::<Timestamp>().ok()?;
            if revision < 2
                || row["updatedAt"] != row["deletedAt"]
                || row["createdAt"].as_str()?.parse::<Timestamp>().ok()? > at
            {
                return None;
            }
            self.0.insert(
                id(row["id"].as_str()?)?,
                Deleted {
                    kind,
                    project,
                    parent,
                    revision,
                    at,
                    matched: false,
                },
            );
        } else if name == "activity" && row["deleted"] == true {
            let item = self.0.get_mut(&id(row["recordId"].as_str()?)?)?;
            if item.matched
                || row["kind"] != item.kind
                || row["revision"].as_str()?.parse::<i64>().ok()? != item.revision
                || row["occurredAt"].as_str()?.parse::<Timestamp>().ok()? != item.at
                || row
                    .iter()
                    .any(|(k, v)| k != "deleted" && v.as_bool() == Some(true))
            {
                return None;
            }
            item.matched = true;
        }
        Some(())
    }

    pub(super) fn complete(&self, live: &FieldIndex) -> bool {
        self.0.values().all(|item| {
            if !item.matched {
                return false;
            }
            let Some(project) = item.project else {
                return true;
            };
            if !live.has_project(project)
                && self.0.get(&project).is_none_or(|p| p.kind != "project")
            {
                return false;
            }
            item.parent.is_none_or(|parent| {
                live.has_task(parent, project)
                    || self
                        .0
                        .get(&parent)
                        .is_some_and(|p| p.kind == "task" && p.project == Some(project))
            })
        })
    }
}
