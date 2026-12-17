//! Selected exports must be self-contained. Check IDs against the uploaded
//! manifest and collections only, without resolving anything on the server.
use std::collections::{BTreeMap, HashMap, HashSet};

use milestones_core::BackupProjects;
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::Value;
use uuid::Uuid;

use crate::backup::data::id;

pub(super) fn projects<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<BackupProjects>, D::Error> {
    let Some(values) = Option::<Vec<String>>::deserialize(input)? else {
        return Ok(None);
    };
    let invalid = || D::Error::custom("invalid project selection");
    if values.len() > BackupProjects::MAX || !values.is_sorted() {
        return Err(invalid());
    }
    let ids = values
        .iter()
        .map(|s| id(s))
        .collect::<Option<_>>()
        .ok_or_else(invalid)?;
    BackupProjects::new(ids).map(Some).map_err(|_| invalid())
}

type Row = BTreeMap<String, Value>;

#[derive(Default)]
pub(super) struct Selection {
    projects: HashSet<Uuid>,
    goals: HashSet<Uuid>,
    linked: HashSet<Uuid>,
    work: HashMap<Uuid, (Uuid, &'static str)>,
    labels: HashMap<Uuid, Option<Uuid>>,
    shared: HashSet<Uuid>,
    views: HashMap<Uuid, Uuid>,
}

impl Selection {
    pub(super) fn new(projects: &BackupProjects) -> Self {
        Self {
            projects: projects.ids().iter().copied().collect(),
            ..Self::default()
        }
    }

    fn target_kind(&self, target: Uuid) -> Option<&'static str> {
        if self.projects.contains(&target) {
            Some("project")
        } else {
            self.work.get(&target).map(|(_, kind)| *kind)
        }
    }

    pub(super) fn record(&mut self, name: &str, row: &Row) -> Option<()> {
        match name {
            "tombstones" => return None,
            "goals" => {
                self.goals.insert(id(row["id"].as_str()?)?);
            }
            "projects" => {
                self.projects
                    .contains(&id(row["id"].as_str()?)?)
                    .then_some(())?;
                if let Some(goal) = row["goalId"].as_str() {
                    self.linked.insert(id(goal)?);
                }
            }
            "dependencies" => {
                for (key, kind) in [("blockerId", "blockerKind"), ("blockedId", "blockedKind")] {
                    let target = id(row[key].as_str()?)?;
                    if self.target_kind(target)? != row[kind].as_str()? {
                        return None;
                    }
                }
            }
            "activity" => {
                let target = id(row["recordId"].as_str()?)?;
                return match row["kind"].as_str()? {
                    "goal" => self.goals.contains(&target),
                    kind => self.target_kind(target)? == kind,
                }
                .then_some(());
            }
            "labels" if row["projectId"].is_null() => {
                let label = id(row["id"].as_str()?)?;
                self.labels.insert(label, None);
                self.shared.insert(label);
            }
            _ => self.project_record(name, row)?,
        }
        Some(())
    }

    fn project_record(&mut self, name: &str, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        if !self.projects.contains(&project) {
            return None;
        }
        match name {
            "tasks" => {
                let kind = if row["parentId"].is_null() {
                    "task"
                } else {
                    "subtask"
                };
                self.work.insert(id(row["id"].as_str()?)?, (project, kind));
            }
            "views" => {
                self.views.insert(id(row["id"].as_str()?)?, project);
            }
            "labels" => {
                self.labels.insert(id(row["id"].as_str()?)?, Some(project));
            }
            "labelAssignments" | "attachments" | "workLinks" => {
                let &(owner_project, kind) = self.work.get(&id(row["workId"].as_str()?)?)?;
                if owner_project != project || kind != row["workKind"].as_str()? {
                    return None;
                }
                if name == "labelAssignments" {
                    let label = id(row["labelId"].as_str()?)?;
                    if self.labels.get(&label)?.is_some_and(|p| p != project) {
                        return None;
                    }
                    self.shared.remove(&label);
                }
            }
            "viewTaskOrder" => {
                let view = id(row["viewId"].as_str()?)?;
                let task = id(row["taskId"].as_str()?)?;
                return (self.views.get(&view) == Some(&project)
                    && self.work.get(&task) == Some(&(project, "task")))
                .then_some(());
            }
            _ => {}
        }
        Some(())
    }

    pub(super) fn complete(&self, count: u32) -> bool {
        // IDs are unique and each exported project passed membership above.
        self.projects.len() == count as usize && self.goals == self.linked && self.shared.is_empty()
    }
}
