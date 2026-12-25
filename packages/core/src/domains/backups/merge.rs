//! Additive restore accepts a complete, detached graph only. Even a live
//! database record owned by the caller cannot satisfy a missing reference.
mod remap;

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    ActivitySource, AppLinks, Attachment, AttachmentScope, Dependency, DependencyId, FieldOption,
    FieldType, FieldValue, Goal, Iteration, IterationSchedule, Label, LabelAssignment, Progress,
    ProjectField, ProjectHeader, ProjectView, Record, TaskStatus, WipLane, WipLimit, WorkHeader,
    WorkParent,
};

pub struct BackupWipLimit {
    pub project: Uuid,
    pub view: Uuid,
    pub limit: WipLimit,
}

pub struct BackupRank {
    pub project: Uuid,
    pub view: Uuid,
    pub task: Uuid,
    pub rank: i64,
}

pub enum BackupTombstone {
    Goal(Record),
    Project(Record),
    Work(WorkParent, Record),
}

impl BackupTombstone {
    pub fn header(&self) -> (&'static str, Record) {
        match *self {
            Self::Goal(record) => ("goal", record),
            Self::Project(record) => ("project", record),
            Self::Work(WorkParent::Project(_), record) => ("task", record),
            Self::Work(WorkParent::Task { .. }, record) => ("subtask", record),
        }
    }
}

pub struct BackupEvent {
    pub id: Uuid,
    pub kind: &'static str,
    pub revision: i64,
    pub at: Timestamp,
    pub changes: Vec<&'static str>,
    pub source: Option<ActivitySource>,
}

/// The child tables are scoped to a definition. Vector position is the
/// persisted order of the live options or the calendar's one-based ordinal.
pub struct BackupField {
    pub definition: ProjectField,
    pub options: Vec<FieldOption>,
    pub schedule: Option<IterationSchedule>,
    pub iterations: Vec<Iteration>,
    pub values: BTreeMap<Uuid, FieldValue>,
}

impl BackupField {
    fn validate(&self, tasks: &HashMap<Uuid, Uuid>) -> Option<()> {
        let field = &self.definition;
        let mut choices = HashSet::new();
        if !self.options.is_empty() {
            field.require_options().ok()?;
            if self.options.len() > 32 {
                return None;
            }
            let mut names = HashSet::new();
            for option in &self.options {
                option.validate().ok()?;
                if !choices.insert(option.id) || !names.insert(option.name.to_lowercase()) {
                    return None;
                }
            }
        }
        if self.schedule.is_some() && self.iterations.is_empty() {
            return None;
        }
        if !self.iterations.is_empty() {
            field.require_iterations().ok()?;
            let mut previous = None;
            for cycle in &self.iterations {
                if !cycle.follows(previous) || !choices.insert(cycle.id) {
                    return None;
                }
                previous = Some(cycle);
            }
        }
        for (task, value) in &self.values {
            if tasks.get(task) != Some(&field.project_id())
                || value.validate().ok()? != field.field_type()
            {
                return None;
            }
            if let FieldValue::SingleSelect(id) | FieldValue::Iteration(id) = value
                && !choices.contains(id)
            {
                return None;
            }
        }
        Some(())
    }
}

#[derive(Default)]
pub struct MergeDraft {
    pub goals: Vec<Goal>,
    pub projects: Vec<ProjectHeader>,
    pub views: Vec<ProjectView>,
    pub wip_limits: Vec<BackupWipLimit>,
    pub fields: BTreeMap<Uuid, BackupField>,
    pub work: Vec<(WorkParent, WorkHeader)>,
    pub work_links: BTreeMap<Uuid, AppLinks>,
    pub labels: Vec<Label>,
    pub assignments: Vec<LabelAssignment>,
    pub dependencies: Vec<Dependency>,
    pub attachments: Vec<(AttachmentScope, Attachment)>,
    pub ranks: Vec<BackupRank>,
    pub history: Vec<BackupEvent>,
    pub tombstones: Vec<BackupTombstone>,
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
            .chain(
                self.fields
                    .values()
                    .map(|f| ("project_field", f.definition.record())),
            )
            .chain(self.labels.iter().map(|l| ("label", l.record())))
            .chain(
                self.assignments
                    .iter()
                    .map(|a| ("label_assignment", a.record())),
            )
            .chain(self.dependencies.iter().map(|d| ("dependency", d.record())))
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
        // A later deletion must still produce restorable history. Creation advances the parent task,
        // so a subtask cannot predate it. A task can come from an older project.
        for (parent, item) in &self.work {
            if let Some(task) = parent.task_id() {
                contains_time(&records.get(&task)?.1, item.record()).then_some(())?;
            }
        }
        self.validate_dependencies()?;
        self.validate_tombstones(owner, &mut records)?;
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
        self.validate_fields(&projects, &tasks)?;
        self.validate_view_sources()?;
        self.validate_view_filters()?;
        self.validate_wip_limits()?;
        self.validate_resources(&projects, &goals)?;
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

    fn validate_fields(&self, projects: &HashSet<Uuid>, tasks: &HashMap<Uuid, Uuid>) -> Option<()> {
        let mut counts = HashMap::<Uuid, usize>::new();
        for (id, field) in &self.fields {
            let project = field.definition.project_id();
            let count = counts.entry(project).or_default();
            *count += 1;
            if field.definition.id() != *id || !projects.contains(&project) || *count > 100 {
                return None;
            }
            field.validate(tasks)?;
        }
        Some(())
    }

    fn validate_view_sources(&self) -> Option<()> {
        for view in &self.views {
            for field in view.visible_field_ids() {
                if self.fields.get(field)?.definition.project_id() != view.project_id() {
                    return None;
                }
            }
            for (id, kinds) in [
                (
                    view.board_column_field_id(),
                    &[FieldType::SingleSelect, FieldType::Iteration][..],
                ),
                (view.roadmap_start_field_id(), &[FieldType::Date][..]),
                (view.roadmap_end_field_id(), &[FieldType::Date][..]),
            ] {
                if let Some(id) = id {
                    let field = &self.fields.get(&id)?.definition;
                    if field.project_id() != view.project_id()
                        || !kinds.contains(&field.field_type())
                    {
                        return None;
                    }
                }
            }
        }
        Some(())
    }

    fn validate_view_filters(&self) -> Option<()> {
        for view in &self.views {
            for (id, kind) in view.parsed_filter().ok()?.field_references() {
                let field = &self.fields.get(&id)?.definition;
                if field.project_id() != view.project_id() || field.field_type() != kind {
                    return None;
                }
            }
        }
        Some(())
    }

    fn validate_wip_limits(&self) -> Option<()> {
        let views: HashMap<_, _> = self.views.iter().map(|view| (view.id(), view)).collect();
        let mut groups = HashMap::<Uuid, Vec<WipLimit>>::new();
        for entry in &self.wip_limits {
            let view = views.get(&entry.view)?;
            let selected = view.board_column_field_id();
            view.require_board().ok()?;
            let lane = entry.limit.lane;
            if view.project_id() != entry.project || !lane.supports(selected.is_some()) {
                return None;
            }
            let valid_lane = match lane {
                WipLane::SingleSelect(id) => self
                    .fields
                    .get(&selected?)?
                    .options
                    .iter()
                    .any(|option| option.id == id),
                WipLane::Iteration(id) => self
                    .fields
                    .get(&selected?)?
                    .iterations
                    .iter()
                    .any(|item| item.id == id),
                _ => true,
            };
            if !valid_lane {
                return None;
            }
            groups.entry(entry.view).or_default().push(entry.limit);
        }
        for limits in groups.values_mut() {
            WipLimit::validate(limits).ok()?;
        }
        Some(())
    }

    fn validate_resources(&self, projects: &HashSet<Uuid>, goals: &HashSet<Uuid>) -> Option<()> {
        let parents: HashMap<_, _> = self
            .work
            .iter()
            .map(|(parent, item)| (item.id(), *parent))
            .collect();
        for (id, links) in &self.work_links {
            if !parents.contains_key(id) || links.as_slice().is_empty() {
                return None;
            }
        }
        let mut labels = HashMap::new();
        for label in &self.labels {
            if label
                .scope()
                .project_id()
                .is_some_and(|id| !projects.contains(&id))
            {
                return None;
            }
            labels.insert(label.id(), label.scope());
        }
        let mut pairs = HashSet::new();
        for assignment in &self.assignments {
            let work = assignment.scope();
            let label = assignment.label_id();
            if parents.get(&work.item_id)? != &work.parent || !pairs.insert((work.item_id, label)) {
                return None;
            }
            labels
                .get(&label)?
                .require_project(work.parent.project_id())
                .ok()?;
        }
        for (scope, file) in &self.attachments {
            if file.target() != scope.target() {
                return None;
            }
            match scope {
                AttachmentScope::Goal(id) => goals.contains(id),
                AttachmentScope::Work(work) => parents.get(&work.item_id)? == &work.parent,
            }
            .then_some(())?;
        }
        Some(())
    }

    // Only explicit edges count. Every endpoint must be a newly imported
    // identity, so an existing database path cannot close a cycle.
    fn validate_dependencies(&self) -> Option<()> {
        if self.dependencies.is_empty() {
            return Some(());
        }
        let mut incoming = HashMap::<DependencyId, usize>::new();
        for project in &self.projects {
            incoming.insert(DependencyId::Project(project.id()), 0);
        }
        for (parent, item) in &self.work {
            let target = match parent {
                WorkParent::Project(_) => DependencyId::Task(item.id()),
                WorkParent::Task { .. } => DependencyId::Subtask(item.id()),
            };
            incoming.insert(target, 0);
        }
        let mut outgoing = HashMap::<DependencyId, HashSet<DependencyId>>::new();
        for edge in &self.dependencies {
            let (from, to) = (edge.blocker(), edge.blocked());
            if !incoming.contains_key(&from) || !outgoing.entry(from).or_default().insert(to) {
                return None;
            }
            *incoming.get_mut(&to)? += 1;
        }
        // Avoid recursion even for a long chain of explicit links.
        let mut ready = incoming
            .iter()
            .filter_map(|(&id, &n)| (n == 0).then_some(id))
            .collect::<Vec<_>>();
        while let Some(id) = ready.pop() {
            if let Some(children) = outgoing.remove(&id) {
                for child in children {
                    let count = incoming.get_mut(&child)?;
                    *count -= 1;
                    if *count == 0 {
                        ready.push(child);
                    }
                }
            }
        }
        outgoing.is_empty().then_some(())
    }

    // Tombstones may only participate in historical paths. All references
    // from the live graph have already been resolved against live entities.
    fn validate_tombstones(
        &self,
        owner: Uuid,
        records: &mut BTreeMap<Uuid, (&'static str, Record)>,
    ) -> Option<()> {
        let mut tasks: HashMap<_, _> = self
            .work
            .iter()
            .filter_map(|(parent, item)| {
                parent
                    .task_id()
                    .is_none()
                    .then_some((item.id(), parent.project_id()))
            })
            .collect();
        for tombstone in &self.tombstones {
            let (kind, record) = tombstone.header();
            if record.owner() != owner
                || !record.is_deleted()
                || record.revision() < 2
                || !precise(record.created_at())
                || !precise(record.updated_at())
                || records.insert(record.id(), (kind, record)).is_some()
            {
                return None;
            }
            if let BackupTombstone::Work(WorkParent::Project(project), _) = tombstone {
                tasks.insert(record.id(), *project);
            }
        }
        for item in &self.tombstones {
            if let BackupTombstone::Work(parent, record) = item {
                let project = parent.project_id();
                let (kind, container) = records.get(&project)?;
                if *kind != "project" || !outlives(container, record) {
                    return None;
                }
                if let Some(task) = parent.task_id()
                    && (tasks.get(&task) != Some(&project)
                        || !contains_time(&records.get(&task)?.1, record))
                {
                    return None;
                }
            }
        }
        Some(())
    }

    fn activity(&mut self, records: &BTreeMap<Uuid, (&str, Record)>) -> Option<()> {
        self.history
            .sort_unstable_by_key(|entry| (entry.id, entry.revision));
        let mut events = self.history.iter().peekable();
        for (id, (kind, record)) in records {
            if !matches!(*kind, "goal" | "project" | "task" | "subtask") {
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
                    || event.changes.contains(&"deleted")
                        != (record.is_deleted() && revision == record.revision())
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

fn contains_time(parent: &Record, child: &Record) -> bool {
    parent.created_at() <= child.created_at() && outlives(parent, child)
}

fn outlives(parent: &Record, child: &Record) -> bool {
    parent
        .deleted_at()
        .is_none_or(|at| child.updated_at() <= at)
}

impl BackupEvent {
    fn valid_changes(&self) -> bool {
        (self.source.is_none() || matches!(self.kind, "project" | "task" | "subtask"))
            && !self.changes.is_empty()
            && self.changes.iter().all(|&field| match field {
                "deleted" => self.changes.len() == 1,
                "title" | "description" => true,
                "icon" | "color" => matches!(self.kind, "goal" | "project"),
                "sortOrder" => self.kind != "project",
                "goalLink" | "readme" | "archived" | "views" | "fields" => self.kind == "project",
                "status" | "startDate" | "endDate" => self.kind != "goal",
                "priority" | "estimate" | "trackedMinutes" => {
                    matches!(self.kind, "task" | "subtask")
                }
                "links" => {
                    matches!(self.kind, "task" | "subtask")
                        && (self.changes.len() == 1
                            || (self.revision == 1 && self.source == Some(ActivitySource::Taskies)))
                }
                "assignees" | "project" => {
                    self.changes.len() == 1 && matches!(self.kind, "task" | "subtask")
                }
                "customFields" => self.kind == "task",
                "progress" => matches!(self.kind, "project" | "task"),
                _ => false,
            })
    }
}
