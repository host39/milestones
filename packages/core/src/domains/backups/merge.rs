//! Additive restore accepts a complete, detached graph only. Even a live
//! database record owned by the caller cannot satisfy a missing reference.
use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    Attachment, AttachmentTarget, Goal, Progress, ProjectHeader, ProjectView, Record, TaskStatus,
    WorkHeader, WorkParent,
};

pub struct BackupRank {
    pub project: Uuid,
    pub view: Uuid,
    pub task: Uuid,
    pub rank: i64,
}

pub struct BackupEvent {
    pub id: Uuid,
    pub kind: &'static str,
    pub revision: i64,
    pub at: Timestamp,
    pub changes: Vec<&'static str>,
}

#[derive(Default)]
pub struct MergeDraft {
    pub goals: Vec<Goal>,
    pub projects: Vec<ProjectHeader>,
    pub views: Vec<ProjectView>,
    pub work: Vec<(WorkParent, WorkHeader)>,
    pub attachments: Vec<(Uuid, Attachment)>,
    pub ranks: Vec<BackupRank>,
    pub history: Vec<BackupEvent>,
}

pub struct MergePlan {
    owner: Uuid,
    records: BTreeMap<Uuid, (&'static str, Record)>,
    draft: MergeDraft,
}

impl MergePlan {
    pub fn owner(&self) -> Uuid {
        self.owner
    }
    pub fn records(&self) -> impl Iterator<Item = (&'static str, Record)> + '_ {
        self.records.values().copied()
    }
    pub fn data(&self) -> &MergeDraft {
        &self.draft
    }
}

fn precise(time: Timestamp) -> bool {
    time.as_nanosecond() % 1_000 == 0
}

impl MergeDraft {
    pub fn validate(mut self, owner: Uuid) -> Option<MergePlan> {
        self.work
            .sort_by_key(|(parent, item)| (parent.task_id().is_some(), item.id()));
        let mut records = BTreeMap::new();
        let all = self
            .goals
            .iter()
            .map(|g| ("goal", g.record()))
            .chain(self.projects.iter().map(|p| ("project", p.record())))
            .chain(self.views.iter().map(|v| ("project_view", v.record())))
            .chain(
                self.attachments
                    .iter()
                    .map(|(_, a)| ("attachment", a.record())),
            )
            .chain(self.work.iter().map(|(parent, w)| {
                (
                    if parent.task_id().is_some() {
                        "subtask"
                    } else {
                        "task"
                    },
                    w.record(),
                )
            }));
        for (kind, record) in all {
            if record.owner() != owner
                || record.is_deleted()
                || !precise(record.created_at())
                || !precise(record.updated_at())
                || record.revision() == i64::MAX
                || records.insert(record.id(), (kind, *record)).is_some()
            {
                return None;
            }
        }
        self.references()?;
        self.validate_attachments()?;
        self.activity(&records)?;
        Some(MergePlan {
            owner,
            records,
            draft: self,
        })
    }

    fn references(&self) -> Option<()> {
        let goals: HashSet<_> = self.goals.iter().map(Goal::id).collect();
        let projects: HashSet<_> = self.projects.iter().map(ProjectHeader::id).collect();
        let views: HashMap<_, _> = self
            .views
            .iter()
            .map(|v| (v.id(), v.project_id()))
            .collect();
        let landing: HashSet<_> = views.values().copied().collect();
        if landing != projects
            || self
                .projects
                .iter()
                .filter_map(ProjectHeader::goal_id)
                .any(|id| !goals.contains(&id))
        {
            return None;
        }
        let tasks = self.validate_work(&projects)?;
        let mut seen = HashSet::new();
        for rank in &self.ranks {
            if views.get(&rank.view) != Some(&rank.project)
                || tasks.get(&rank.task) != Some(&rank.project)
                || !seen.insert((rank.view, rank.task))
            {
                return None;
            }
        }
        Some(())
    }

    fn validate_work(&self, projects: &HashSet<Uuid>) -> Option<HashMap<Uuid, Uuid>> {
        let mut progress = HashMap::<Uuid, Progress>::new();
        let mut tasks = HashMap::new();
        for (parent, item) in &self.work {
            match *parent {
                WorkParent::Project(id) => {
                    projects.contains(&id).then_some(())?;
                    tasks.insert(item.id(), id);
                    let totals = progress.entry(id).or_default();
                    totals.total += 1;
                    totals.done += usize::from(item.status() == TaskStatus::Done);
                }
                WorkParent::Task {
                    project_id,
                    task_id,
                } => {
                    (tasks.get(&task_id) == Some(&project_id)).then_some(())?;
                }
            }
        }
        // Preserve the archived status exactly. Never silently repair the graph
        // or manufacture a status change without its corresponding revision.
        for project in &self.projects {
            let totals = progress.remove(&project.id()).unwrap_or_default();
            if project.status().after_progress(totals) != project.status() {
                return None;
            }
        }
        Some(tasks)
    }

    fn validate_attachments(&self) -> Option<()> {
        let parents: HashMap<_, _> = self
            .work
            .iter()
            .map(|(parent, item)| (item.id(), parent))
            .collect();
        for (project, file) in &self.attachments {
            let (id, leaf) = match file.target() {
                AttachmentTarget::Task(id) => (id, false),
                AttachmentTarget::Subtask(id) => (id, true),
            };
            let parent = parents.get(&id)?;
            (parent.project_id() == *project && parent.task_id().is_some() == leaf).then_some(())?;
        }
        Some(())
    }

    fn activity(&mut self, records: &BTreeMap<Uuid, (&str, Record)>) -> Option<()> {
        self.history
            .sort_unstable_by_key(|entry| (entry.id, entry.revision));
        let mut events = self.history.iter().peekable();
        for (id, (kind, record)) in records {
            if matches!(*kind, "project_view" | "attachment") {
                continue;
            }
            let mut revision = 0;
            let mut at = record.created_at();
            while let Some(event) = events.next_if(|e| e.id == *id) {
                revision += 1;
                if event.kind != *kind
                    || event.revision != revision
                    || !precise(event.at)
                    || event.at < at
                    || (revision == 1 && event.at != at)
                    || !event.valid_changes()
                {
                    return None;
                }
                at = event.at;
            }
            if revision != record.revision() || at != record.updated_at() {
                return None;
            }
        }
        events.next().is_none().then_some(())
    }
}

impl BackupEvent {
    fn valid_changes(&self) -> bool {
        !self.changes.is_empty()
            && self.changes.iter().all(|&field| match field {
                "title" | "description" => true,
                "icon" | "color" => matches!(self.kind, "goal" | "project"),
                "sortOrder" => self.kind != "project",
                "goalLink" | "readme" | "archived" | "views" | "fields" => self.kind == "project",
                "status" | "startDate" | "endDate" => self.kind != "goal",
                "priority" | "estimate" | "trackedMinutes" => {
                    matches!(self.kind, "task" | "subtask")
                }
                "customFields" => self.kind == "task",
                "progress" => matches!(self.kind, "project" | "task"),
                _ => false,
            })
    }
}
