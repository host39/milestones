//! The records of the account in the collections of a backup, and back. They are those that the
//! server puts into the backup of any other account, so each of them restores on both.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use milestones_core::domains::sealed::RecordKind;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentTarget, BackupEvent, BackupTombstone, DependencyId,
    DomainError, DomainResult, FieldType, FieldValue, Goal, IterationSchedule, MergePlan,
    Presentation, ProjectFields, ProjectHeader, ProjectStatus, Record, Schedule, TaskDetails,
    TaskSort, TaskStatus, WipLane, WipLimit, WorkFields, WorkHeader, WorkParent,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::rows::{AttachmentRow, Concerned, Event, FieldRow, ProjectRow, ViewRow, WorkRow, name};
use crate::store::{Data, Store, is_live};

/// Names of a changed field in a backup and in a history.
const CHANGES: [(&str, &str); 22] = [
    ("title", "title"),
    ("description", "description"),
    ("icon", "icon"),
    ("color", "color"),
    ("sortOrder", "order"),
    ("goalLink", "goalId"),
    ("readme", "readme"),
    ("startDate", "start"),
    ("endDate", "end"),
    ("archived", "archived"),
    ("status", "status"),
    ("progress", "progress"),
    ("views", "views"),
    ("deleted", "deletedAt"),
    ("priority", "priority"),
    ("estimate", "estimate"),
    ("trackedMinutes", "trackedMinutes"),
    ("fields", "fields"),
    ("customFields", "customFields"),
    ("links", "links"),
    ("assignees", "assignees"),
    ("project", "projectId"),
];

/// A backup holds nothing of a deleted record, but a row needs a title. Nobody sees it.
const DELETED: &str = "Deleted";

/// What goes into the archive.
#[derive(Default)]
pub struct Backup {
    /// Rows by collection, with times in microseconds.
    pub rows: BTreeMap<&'static str, Vec<String>>,
    /// The attachments, in the order of their rows.
    pub files: Vec<Attachment>,
    /// Records that the archive could only keep in part.
    pub omissions: BTreeSet<(RecordKind, Uuid)>,
}

/// Where the sealed file of a restored attachment is, and its key.
#[derive(Clone, Debug)]
pub struct NewFile {
    pub id: Uuid,
    pub key: String,
}

fn color([red, green, blue]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, red, green, blue])
}

fn target_id(target: AttachmentTarget) -> Uuid {
    match target {
        AttachmentTarget::Goal(id) | AttachmentTarget::Task(id) | AttachmentTarget::Subtask(id) => {
            id
        }
    }
}

fn endpoint(end: DependencyId) -> (Uuid, &'static str) {
    match end {
        DependencyId::Project(id) => (id, "project"),
        DependencyId::Task(id) => (id, "task"),
        DependencyId::Subtask(id) => (id, "subtask"),
    }
}

fn kind_of(row: &WorkRow) -> &'static str {
    if row.is_task() { "task" } else { "subtask" }
}

fn conflict() -> DomainError {
    DomainError::business_rule(
        "The backup overlaps existing records. No records were imported.",
        "BACKUP_CONFLICT",
    )
}

/// Reads the records for a backup of the whole account or of some of its projects.
struct Reader<'a> {
    data: &'a Data,
    owner: Uuid,
    /// `None` for the whole account.
    selected: Option<&'a BTreeSet<Uuid>>,
    include_attachments: bool,
    include_linked_goals: bool,
    /// Entries of each record in the order they were made.
    history: HashMap<Uuid, Vec<&'a Event>>,
    rows: BTreeMap<&'static str, Vec<String>>,
    files: Vec<Attachment>,
    omissions: BTreeSet<(RecordKind, Uuid)>,
    omitted_work: BTreeSet<Uuid>,
}

impl<'a> Reader<'a> {
    fn push(&mut self, collection: &'static str, row: &Value) {
        let rows = self.rows.entry(collection).or_default();
        rows.push(row.to_string());
    }

    /// Adds what every record has. The history of a record that a backup replaced goes on in the
    /// new one, and only the new part is in the next backup. A record without a history counts on.
    fn push_record(&mut self, collection: &'static str, record: &Record, mut row: Value) {
        let events = self.history.get(&record.id());
        let before = events
            .and_then(|events| events.first())
            .map_or(0, |event| event.revision - 1);
        row["id"] = json!(record.id());
        row["revision"] = json!((record.revision() - before).to_string());
        row["createdAt"] = json!(record.created_at().as_microsecond());
        row["updatedAt"] = json!(record.updated_at().as_microsecond());
        self.push(collection, &row);
    }

    fn has(&self, record: &Record, project: Uuid) -> bool {
        is_live(record, self.owner)
            && match self.selected {
                Some(selected) => selected.contains(&project),
                None => self.data.live_project(self.owner, project).is_some(),
            }
    }

    fn projects(&self) -> Vec<&'a ProjectRow> {
        let rows = self.data.projects.values();
        rows.filter(|row| self.has(row.record(), row.id()))
            .collect()
    }

    fn work(&self) -> Vec<&'a WorkRow> {
        self.data
            .work
            .iter()
            .filter(|(id, row)| {
                !self.omitted_work.contains(id) && self.has(row.record(), row.parent.project_id())
            })
            .map(|(_, row)| row)
            .collect()
    }

    fn omits_work_target(&self, id: Uuid, task: bool) -> DomainResult<bool> {
        if !self.omitted_work.contains(&id) {
            return Ok(false);
        }
        if self
            .data
            .work
            .get(id)
            .is_some_and(|row| row.is_task() != task)
        {
            return Err(inconsistent_parent());
        }
        Ok(true)
    }

    fn omits_endpoint(&self, target: DependencyId) -> DomainResult<bool> {
        match target {
            DependencyId::Project(_) => Ok(false),
            DependencyId::Task(id) => self.omits_work_target(id, true),
            DependencyId::Subtask(id) => self.omits_work_target(id, false),
        }
    }

    /// The database orders what belongs to a field by project and field.
    fn fields(&self) -> Vec<&'a FieldRow> {
        let rows = self.data.fields.values();
        let mut fields: Vec<_> = rows
            .filter(|row| self.has(row.record(), row.field.project_id()))
            .collect();
        fields.sort_by_key(|row| (row.field.project_id(), row.field.id()));
        fields
    }

    fn views(&self) -> Vec<&'a ViewRow> {
        let rows = self.data.views.values();
        rows.filter(|row| self.has(row.record(), row.view.project_id()))
            .collect()
    }

    fn read_all(&mut self) -> DomainResult<()> {
        let mut history: BTreeSet<Uuid> = BTreeSet::new();
        history.extend(self.read_projects()?);
        history.extend(self.read_work()?);
        self.read_fields()?;
        self.read_views()?;
        self.read_links()?;
        if self.selected.is_none() {
            history.extend(self.read_tombstones());
        }
        self.read_history(&history)
    }

    /// Goals and projects.
    fn read_projects(&mut self) -> DomainResult<Vec<Uuid>> {
        let projects = self.projects();
        let linked: BTreeSet<Uuid> = projects
            .iter()
            .filter_map(|row| {
                self.include_linked_goals
                    .then(|| row.header.goal_id())
                    .flatten()
            })
            .collect();
        let mut ids = Vec::new();
        for goal in self.data.goals.values() {
            let is_wanted = self.selected.is_none() || linked.contains(&goal.id());
            if !is_wanted || !is_live(goal.record(), self.owner) {
                continue;
            }
            let fields = goal.presentation();
            let row = json!({
                "title": goal.title(),
                "description": fields.description,
                "icon": fields.icon,
                "color": fields.color.map(color),
                "sortOrder": goal.order(),
            });
            self.push_record("goals", goal.record(), row);
            ids.push(goal.id());
        }
        for project in projects {
            let fields = project.header.fields();
            let row = json!({
                "title": fields.title,
                "goalId": self.include_linked_goals.then(|| project.header.goal_id()).flatten(),
                "shortDescription": fields.presentation.description,
                "readme": fields.readme,
                "icon": fields.presentation.icon,
                "color": fields.presentation.color.map(color),
                "startDate": fields.schedule.start(),
                "endDate": fields.schedule.end(),
                "archived": fields.archived,
                "status": name(project.header.status())?,
            });
            self.push_record("projects", project.record(), row);
            ids.push(project.id());
        }
        Ok(ids)
    }

    fn read_work(&mut self) -> DomainResult<Vec<Uuid>> {
        let mut ids = Vec::new();
        for work in self.work() {
            let (id, project) = (work.id(), work.parent.project_id());
            let fields = work.item.fields();
            let details = &fields.details;
            let row = json!({
                "projectId": project,
                "parentId": work.parent.task_id(),
                "title": fields.title,
                "description": details.description,
                "status": name(work.item.status())?,
                "priority": name(details.priority)?,
                "sortOrder": fields.order,
                "startDate": details.schedule.start(),
                "dueDate": details.schedule.end(),
                "estimatePoints": details.estimate.map(|estimate| estimate.points()),
                "trackedMinutes": details.tracked_minutes,
            });
            self.push_record("tasks", work.record(), row);
            ids.push(id);
            for (position, link) in self
                .data
                .work_links
                .get(id)
                .into_iter()
                .flat_map(|private| private.links.as_slice())
                .enumerate()
            {
                let row = json!({
                    "projectId": project,
                    "workId": id,
                    "workKind": kind_of(work),
                    "position": position,
                    "app": link.app().as_str(),
                    "server": link.server(),
                    "remoteId": link.id(),
                });
                self.push("workLinks", &row);
            }
            for (field, value) in &work.values {
                let Some(definition) = self
                    .data
                    .fields
                    .get(*field)
                    .filter(|row| is_live(row.record(), self.owner))
                else {
                    continue;
                };
                // An option removal or field conversion can cross a value written
                // on another device. Keep the live value and mark the backup as partial.
                let unavailable = match value {
                    FieldValue::Text(_) => true,
                    FieldValue::SingleSelect(option) => !definition.has_option(*option),
                    _ => false,
                };
                if unavailable
                    && work.is_task()
                    && definition.field.project_id() == project
                    && definition.field.field_type() == FieldType::SingleSelect
                {
                    self.omissions.insert((RecordKind::Work, id));
                    continue;
                }
                self.push_value(project, id, *field, value)?;
            }
            for (view, rank) in &work.ranks {
                let is_kept = self.data.views.get(*view);
                if is_kept.is_some_and(|row| is_live(row.record(), self.owner)) {
                    let row = json!({
                        "projectId": project,
                        "viewId": view,
                        "taskId": id,
                        "rank": rank.to_string(),
                    });
                    self.push("viewTaskOrder", &row);
                }
            }
        }
        Ok(ids)
    }

    fn push_value(
        &mut self,
        project: Uuid,
        task: Uuid,
        field: Uuid,
        value: &FieldValue,
    ) -> DomainResult<()> {
        let mut row = json!({
            "projectId": project,
            "taskId": task,
            "fieldId": field,
            "fieldType": name(value.validate()?)?,
            "textValue": null,
            "dateValue": null,
            "numberValue": null,
            "optionId": null,
            "iterationId": null,
        });
        match value {
            FieldValue::Text(text) => row["textValue"] = json!(text),
            FieldValue::Number(number) => row["numberValue"] = json!(number),
            FieldValue::Date(date) => row["dateValue"] = json!(date),
            FieldValue::SingleSelect(id) => row["optionId"] = json!(id),
            FieldValue::Iteration(id) => row["iterationId"] = json!(id),
        }
        self.push("fieldValues", &row);
        Ok(())
    }

    fn read_fields(&mut self) -> DomainResult<()> {
        for row in self.fields() {
            let field = &row.field;
            let field_type = name(field.field_type())?;
            let definition = json!({
                "projectId": field.project_id(),
                "title": field.title(),
                "fieldType": field_type,
                "sortOrder": field.order(),
                "unit": field.unit(),
                "autoDurationDays": row.schedule.map(IterationSchedule::duration_days),
                "autoBreakDays": row.schedule.map(IterationSchedule::break_days),
            });
            self.push_record("fields", field.record(), definition);
            for (order, option) in row.options.iter().enumerate() {
                let option = json!({
                    "id": option.id,
                    "projectId": field.project_id(),
                    "fieldId": field.id(),
                    "fieldType": field_type,
                    "sortOrder": order,
                    "name": option.name,
                    "color": color(option.color),
                    "description": option.description,
                });
                self.push("fieldOptions", &option);
            }
            for iteration in &row.iterations {
                let iteration = json!({
                    "id": iteration.id,
                    "projectId": field.project_id(),
                    "fieldId": field.id(),
                    "fieldType": field_type,
                    "ordinal": iteration.ordinal,
                    "firstDate": iteration.first_date,
                    "lastDate": iteration.last_date,
                    "durationDays": iteration.duration_days,
                    "name": iteration.name,
                });
                self.push("fieldIterations", &iteration);
            }
        }
        Ok(())
    }

    fn read_views(&mut self) -> DomainResult<()> {
        for ViewRow { view, limits } in self.views() {
            let (id, project) = (view.id(), view.project_id());
            let sort = view.sort().levels();
            let field = |level: usize| sort.get(level).map(|sort| name(sort.field)).transpose();
            let direction = |level: usize| {
                let sort: Option<&TaskSort> = sort.get(level);
                sort.map(|sort| name(sort.direction)).transpose()
            };
            let row = json!({
                "projectId": project,
                "title": view.title(),
                "layout": name(view.layout())?,
                "taskFilter": view.filter(),
                "sortOrder": view.order(),
                "sortField": field(0)?,
                "sortDirection": direction(0)?,
                "thenField": field(1)?,
                "thenDirection": direction(1)?,
                "boardColumnFieldId": view.board_column_field_id(),
                "roadmapStartFieldId": view.roadmap_start_field_id(),
                "roadmapEndFieldId": view.roadmap_end_field_id(),
                "boardSwimlane": name(view.board_swimlane())?,
                "tableGrouping": view.table_grouping().as_str(),
                "tableColumnWidths": view.table_column_widths(),
                "tableColumns": view.table_columns(),
            });
            self.push_record("views", view.record(), row);
            for field in view.visible_field_ids() {
                let row = json!({"projectId": project, "viewId": id, "fieldId": field});
                self.push("viewVisibleFields", &row);
            }
            for limit in limits {
                // A fresh device may see the missing option before it can confirm retirement.
                // Omit the limit from the archive and leave it intact on the device.
                if let WipLane::SingleSelect(option) = limit.lane
                    && let Some(field) = view.board_column_field_id()
                    && let Some(row) = self.data.live_field(self.owner, project, field)
                    && row.field.id() == field
                    && row.field.field_type() == FieldType::SingleSelect
                    && !row.has_option(option)
                {
                    self.omissions.insert((RecordKind::View, id));
                    continue;
                }
                let (kind, lane) = limit.lane.key();
                let row = json!({
                    "projectId": project,
                    "viewId": id,
                    "laneKind": kind,
                    "laneId": (!lane.is_nil()).then_some(lane),
                    "maxItems": limit.max_items,
                });
                self.push("viewWipLimits", &row);
            }
        }
        Ok(())
    }

    /// Labels, dependencies and attachments.
    fn read_links(&mut self) -> DomainResult<()> {
        let data = self.data;
        let owner = self.owner;
        let work: HashMap<Uuid, &WorkRow> =
            self.work().into_iter().map(|row| (row.id(), row)).collect();
        let mut assignments = Vec::new();
        for assignment in data
            .assignments
            .values()
            .filter(|row| is_live(row.record(), owner))
        {
            let scope = assignment.scope();
            if self.omits_work_target(scope.item_id, scope.parent.task_id().is_none())? {
                if data
                    .work
                    .get(scope.item_id)
                    .is_some_and(|row| row.parent != scope.parent)
                {
                    return Err(inconsistent_parent());
                }
                self.omissions
                    .insert((RecordKind::LabelAssignment, assignment.id()));
            } else if work.contains_key(&scope.item_id) {
                assignments.push(assignment);
            }
        }
        let assigned: BTreeSet<Uuid> = assignments.iter().map(|row| row.label_id()).collect();
        for label in data.labels.values() {
            let project = label.scope().project_id();
            let is_wanted = match project {
                Some(project) => self.has(label.record(), project),
                None => {
                    is_live(label.record(), self.owner)
                        && (self.selected.is_none() || assigned.contains(&label.id()))
                }
            };
            if is_wanted {
                let links = label.links().as_slice().iter();
                let links: Vec<[&str; 3]> = links
                    .map(|link| [link.app().as_str(), link.server(), link.id()])
                    .collect();
                let row = json!({
                    "projectId": project,
                    "name": label.name(),
                    "description": label.description(),
                    "color": color(label.color()),
                    "labelLinks": links,
                });
                self.push_record("labels", label.record(), row);
            }
        }
        for assignment in assignments {
            let work = work[&assignment.scope().item_id];
            let row = json!({
                "projectId": work.parent.project_id(),
                "workId": work.id(),
                "workKind": kind_of(work),
                "labelId": assignment.label_id(),
            });
            self.push_record("labelAssignments", assignment.record(), row);
        }
        let projects: BTreeSet<Uuid> = self.projects().iter().map(|row| row.id()).collect();
        for dependency in data
            .dependencies
            .values()
            .filter(|row| is_live(row.record(), owner))
        {
            let blocker_omitted = self.omits_endpoint(dependency.blocker())?;
            let blocked_omitted = self.omits_endpoint(dependency.blocked())?;
            if blocker_omitted || blocked_omitted {
                self.omissions
                    .insert((RecordKind::Dependency, dependency.record().id()));
                continue;
            }
            let [(blocker, blocker_kind), (blocked, blocked_kind)] =
                [dependency.blocker(), dependency.blocked()].map(endpoint);
            let is_here = |id| work.contains_key(&id) || projects.contains(&id);
            if is_here(blocker) && is_here(blocked) {
                let row = json!({
                    "blockerId": blocker,
                    "blockerKind": blocker_kind,
                    "blockedId": blocked,
                    "blockedKind": blocked_kind,
                });
                self.push_record("dependencies", dependency.record(), row);
            }
        }
        self.read_attachments(&work)
    }

    fn read_attachments(&mut self, work: &HashMap<Uuid, &WorkRow>) -> DomainResult<()> {
        if !self.include_attachments {
            return Ok(());
        }
        let data = self.data;
        for AttachmentRow { item, .. } in data.attachments.values() {
            if !is_live(item.record(), self.owner) {
                continue;
            }
            let target = item.target();
            let omitted = match target {
                AttachmentTarget::Goal(_) => false,
                AttachmentTarget::Task(id) => self.omits_work_target(id, true)?,
                AttachmentTarget::Subtask(id) => self.omits_work_target(id, false)?,
            };
            if omitted {
                self.omissions.insert((RecordKind::Attachment, item.id()));
                continue;
            }
            let (goal, work) = match target {
                // The server leaves the files of goals out of a selection.
                AttachmentTarget::Goal(id) if self.selected.is_none() => {
                    if data.retained_goal_attachment(self.owner, item) {
                        // Keep a file that arrived after a different device deleted
                        // its goal. The archive cannot restore it to that target.
                        self.omissions.insert((RecordKind::Attachment, item.id()));
                        continue;
                    }
                    (Some(id), None)
                }
                AttachmentTarget::Goal(_) => continue,
                _ => (None, work.get(&target_id(target))),
            };
            if goal.is_none() && work.is_none() {
                continue;
            }
            let row = json!({
                "goalId": goal,
                "projectId": work.map(|work| work.parent.project_id()),
                "workId": work.map(|work| work.id()),
                "workKind": work.map(|work| kind_of(work)),
                "name": item.file_name(),
                "mimeType": item.media_type(),
                "size": item.byte_size(),
            });
            self.push_record("attachments", item.record(), row);
            self.files.push(item.clone());
        }
        Ok(())
    }

    /// Deleted records keep their history, without what they said.
    fn read_tombstones(&mut self) -> Vec<Uuid> {
        let data = self.data;
        let goals = data
            .goals
            .iter()
            .map(|(id, row)| (id, row.record(), "goal", None));
        let projects = data
            .projects
            .iter()
            .map(|(id, row)| (id, row.record(), "project", None));
        let work = data
            .work
            .iter()
            .map(|(id, row)| (id, row.record(), kind_of(row), Some(row.parent)));
        let mut ids = Vec::new();
        for (id, record, kind, parent) in goals.chain(projects).chain(work) {
            if parent.is_some() && self.omitted_work.contains(&id) {
                continue;
            }
            let Some(deleted) = record.deleted_at().filter(|_| record.owner() == self.owner) else {
                continue;
            };
            let row = json!({
                "kind": kind,
                "deletedAt": deleted.as_microsecond(),
                "projectId": parent.map(WorkParent::project_id),
                "parentId": parent.and_then(WorkParent::task_id),
            });
            self.push_record("tombstones", record, row);
            ids.push(record.id());
        }
        ids
    }

    fn read_history(&mut self, records: &BTreeSet<Uuid>) -> DomainResult<()> {
        for id in records {
            let kind = match self.data.work.get(*id) {
                Some(row) => kind_of(row),
                None if self.data.projects.contains(*id) => "project",
                None => "goal",
            };
            for (revision, event) in (1..).zip(self.history.remove(id).unwrap_or_default()) {
                let mut row = json!({
                    "recordId": id,
                    "kind": kind,
                    "revision": i64::to_string(&revision),
                    "occurredAt": event.at.as_microsecond(),
                });
                for (change, field) in CHANGES {
                    row[change] = json!(event.fields.iter().any(|name| name == field));
                }
                if let Some(source) = event.source {
                    row["source"] = json!(source.as_str());
                }
                self.push("activity", &row);
            }
        }
        Ok(())
    }
}

/// Puts the records of a backup into the store.
struct Writer<'a> {
    data: &'a mut Data,
    owner: Uuid,
    /// The last revision of the records that the backup replaces.
    before: BTreeMap<Uuid, i64>,
    /// Projects that assistants may not read. A project keeps that when a backup replaces it.
    excluded: BTreeSet<Uuid>,
    exclude_imported_projects: bool,
}

impl Writer<'_> {
    fn before(&self, id: Uuid) -> i64 {
        self.before.get(&id).copied().unwrap_or_default()
    }

    /// A record that takes the place of another one goes on from its revision, so that no device
    /// takes one for the other.
    fn record(&self, record: &Record) -> DomainResult<Record> {
        let revision = record
            .revision()
            .checked_add(self.before(record.id()))
            .ok_or_else(conflict)?;
        Record::restore(
            self.owner,
            record.id(),
            record.created_at(),
            record.updated_at(),
            revision,
            record.deleted_at(),
        )
    }

    /// Removes everything the account owns, and what others wrote about it.
    fn clear(&mut self) {
        let owner = self.owner;
        let projects = self.data.projects.values();
        let excluded =
            projects.filter(|row| row.record().owner() == owner && row.assistant_excluded);
        self.excluded = excluded.map(ProjectRow::id).collect();
        let mut before = BTreeMap::new();
        macro_rules! clear {
            ($($table:ident),+) => {
                $(for (id, revision) in self
                    .data
                    .$table
                    .iter()
                    .filter(|(_, row)| row.record().owner() == owner)
                    .map(|(id, row)| (id, row.record().revision()))
                    .collect::<Vec<_>>()
                {
                    self.data.$table.remove(id);
                    before.insert(id, revision);
                })+
            };
        }
        clear!(
            goals,
            projects,
            work,
            fields,
            views,
            labels,
            assignments,
            dependencies,
            attachments
        );
        macro_rules! clear_about {
            ($table:ident, |$row:ident| $about:expr) => {
                for id in self
                    .data
                    .$table
                    .iter()
                    .filter(|(_, $row)| before.contains_key(&$about))
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>()
                {
                    self.data.$table.remove(id);
                }
            };
        }
        clear_about!(comments, |row| row.task);
        clear_about!(updates, |row| row.target.id());
        clear_about!(events, |row| row.record);
        for id in before.keys() {
            self.data.work_links.remove(*id);
            self.data.progress.remove(*id);
        }
        self.before = before;
    }

    fn write(&mut self, plan: &MergePlan, files: &HashMap<Uuid, NewFile>) -> DomainResult<()> {
        self.write_projects(plan)?;
        self.write_work(plan)?;
        self.write_links(plan, files)?;
        for tombstone in &plan.data().tombstones {
            self.write_tombstone(tombstone)?;
        }
        for event in &plan.data().history {
            self.write_event(event);
        }
        Ok(())
    }

    fn write_projects(&mut self, plan: &MergePlan) -> DomainResult<()> {
        let draft = plan.data();
        for goal in &draft.goals {
            let record = self.record(goal.record())?;
            self.data
                .goals
                .set(record.id(), goal.clone().with_record(record));
        }
        for header in &draft.projects {
            let record = self.record(header.record())?;
            let row = ProjectRow {
                header: header.clone().with_record(record),
                assistant_excluded: self.exclude_imported_projects
                    || self.excluded.contains(&record.id()),
                samples: BTreeMap::new(),
            };
            self.data.projects.set(record.id(), row);
        }
        for field in draft.fields.values() {
            let record = self.record(field.definition.record())?;
            let row = FieldRow {
                field: field.definition.clone().with_record(record),
                options: field.options.clone(),
                retired: Vec::new(),
                iterations: field.iterations.clone(),
                schedule: field.schedule,
            };
            self.data.fields.set(record.id(), row);
        }
        for view in &draft.views {
            let record = self.record(view.record())?;
            let limits = draft.wip_limits.iter();
            let mut limits: Vec<WipLimit> = limits
                .filter(|entry| entry.view == view.id())
                .map(|entry| entry.limit)
                .collect();
            WipLimit::validate(&mut limits)?;
            let view = view.clone().with_record(record);
            self.data.views.set(record.id(), ViewRow { view, limits });
        }
        Ok(())
    }

    fn write_work(&mut self, plan: &MergePlan) -> DomainResult<()> {
        let draft = plan.data();
        let mut rows = BTreeMap::new();
        for (parent, item) in &draft.work {
            let record = self.record(item.record())?;
            let row = WorkRow::new(*parent, item.clone().with_record(record));
            if let Some(links) = draft.work_links.get(&item.id()) {
                self.data.replace_links(item.id(), links.clone());
            }
            rows.insert(item.id(), row);
        }
        for (field, definition) in &draft.fields {
            for (task, value) in &definition.values {
                if let Some(row) = rows.get_mut(task) {
                    row.values.insert(*field, value.clone());
                }
            }
        }
        for rank in &draft.ranks {
            if let Some(row) = rows.get_mut(&rank.task) {
                row.ranks.insert(rank.view, rank.rank);
            }
        }
        for (id, row) in rows {
            self.data.work.set(id, row);
        }
        Ok(())
    }

    fn write_links(
        &mut self,
        plan: &MergePlan,
        files: &HashMap<Uuid, NewFile>,
    ) -> DomainResult<()> {
        let draft = plan.data();
        for label in &draft.labels {
            let record = self.record(label.record())?;
            self.data
                .labels
                .set(record.id(), label.clone().with_record(record));
        }
        for assignment in &draft.assignments {
            let record = self.record(assignment.record())?;
            self.data
                .assignments
                .set(record.id(), assignment.clone().with_record(record));
        }
        for dependency in &draft.dependencies {
            let record = self.record(dependency.record())?;
            self.data
                .dependencies
                .set(record.id(), dependency.clone().with_record(record));
        }
        for (scope, item) in &draft.attachments {
            let record = self.record(item.record())?;
            let file = files.get(&item.id()).ok_or_else(|| {
                DomainError::internal("device.backup.file", "an attachment without its file")
            })?;
            let fields = AttachmentFields {
                file_name: item.file_name().to_owned(),
                media_type: item.media_type().to_owned(),
                byte_size: item.byte_size(),
            };
            let row = AttachmentRow {
                item: Attachment::restore_stored(record, scope.target(), fields, file.id)?,
                key: Some(file.key.clone()),
            };
            self.data.attachments.set(record.id(), row);
        }
        Ok(())
    }

    fn write_tombstone(&mut self, tombstone: &BackupTombstone) -> DomainResult<()> {
        let presentation = Presentation {
            description: String::new(),
            icon: String::new(),
            color: None,
        };
        match tombstone {
            BackupTombstone::Goal(record) => {
                let record = self.record(record)?;
                let goal = Goal::restore(record, DELETED, presentation, 0)?;
                self.data.goals.set(record.id(), goal);
            }
            BackupTombstone::Project(record) => {
                let record = self.record(record)?;
                let fields = ProjectFields {
                    title: DELETED.to_owned(),
                    presentation,
                    readme: String::new(),
                    schedule: Schedule::default(),
                    archived: false,
                };
                let header = ProjectHeader::restore(record, None, fields, ProjectStatus::Open)?;
                let row = ProjectRow {
                    header,
                    assistant_excluded: false,
                    samples: BTreeMap::new(),
                };
                self.data.projects.set(record.id(), row);
            }
            BackupTombstone::Work(parent, record) => {
                let record = self.record(record)?;
                let fields = WorkFields {
                    title: DELETED.to_owned(),
                    details: TaskDetails::default(),
                    order: 0,
                };
                let item = WorkHeader::restore(record, fields, TaskStatus::Todo)?;
                self.data.work.set(record.id(), WorkRow::new(*parent, item));
            }
        }
        Ok(())
    }

    fn write_event(&mut self, event: &BackupEvent) {
        let fields = CHANGES
            .iter()
            .filter(|(change, _)| event.changes.contains(change))
            .map(|(_, field)| (*field).to_owned())
            .collect();
        let row = Event {
            record: event.id,
            revision: event.revision + self.before(event.id),
            actor: self.owner,
            at: event.at,
            source: event.source,
            fields,
            concerned: Concerned::default(),
        };
        self.data
            .events
            .set(milestones_core::clock::identifier(), row);
    }
}

fn inconsistent_parent() -> DomainError {
    DomainError::business_rule(
        "Some work has inconsistent parent references. Try again after synchronizing.",
        "BACKUP_INCOMPLETE",
    )
}

fn omitted_work(
    data: &Data,
    owner: Uuid,
    unreadable: Option<&BTreeSet<(RecordKind, Uuid)>>,
) -> BTreeSet<Uuid> {
    let Some(unreadable) = unreadable else {
        return BTreeSet::new();
    };
    let absent = |id| unreadable.contains(&(RecordKind::Work, id)) && !data.work.contains(id);
    let mut omitted: BTreeSet<_> = unreadable
        .iter()
        .filter_map(|&(kind, id)| (kind == RecordKind::Work && absent(id)).then_some(id))
        .collect();
    if omitted.is_empty() {
        return omitted;
    }
    for (id, row) in data.work.iter() {
        let WorkParent::Task {
            project_id,
            task_id,
        } = row.parent
        else {
            continue;
        };
        if row.id() != id || row.record().owner() != owner || !absent(task_id) {
            continue;
        }
        let project_matches = match data.projects.get(project_id) {
            Some(project) => {
                project.id() == project_id
                    && project.record().owner() == owner
                    && (!row.is_live() || !project.record().is_deleted())
            }
            None => !row.is_live() && unreadable.contains(&(RecordKind::Project, project_id)),
        };
        if project_matches {
            omitted.insert(id);
        }
    }
    omitted
}

fn work_without_project(data: &Data, owner: Uuid) -> impl Iterator<Item = &WorkRow> {
    data.work.values().filter(move |row| {
        is_live(row.record(), owner) && data.live_project(owner, row.parent.project_id()).is_none()
    })
}

impl Store {
    /// A task without a readable, live project would silently disappear from an export.
    pub fn orphaned_tasks(&self, owner: Uuid) -> usize {
        self.read(|data| work_without_project(data, owner).count())
    }

    pub fn orphaned_work(&self, owner: Uuid) -> Vec<(Uuid, Uuid)> {
        self.read(|data| {
            work_without_project(data, owner)
                .map(|work| (work.id(), work.parent.project_id()))
                .collect()
        })
    }

    /// What a backup of the account has, or of the `selected` ones of its projects.
    pub fn back_up(
        &self,
        owner: Uuid,
        selected: Option<&BTreeSet<Uuid>>,
        include_attachments: bool,
    ) -> DomainResult<Backup> {
        self.read_backup(owner, selected, include_attachments, true, None)
    }

    pub fn back_up_with_unreadable_work(
        &self,
        owner: Uuid,
        include_attachments: bool,
        unreadable: &BTreeSet<(RecordKind, Uuid)>,
    ) -> DomainResult<Backup> {
        self.read_backup(owner, None, include_attachments, true, Some(unreadable))
    }

    /// The project selection of an AI connection excludes its projects' parent goals.
    pub fn back_up_for_assistant(
        &self,
        owner: Uuid,
        selected: Option<&BTreeSet<Uuid>>,
        include_attachments: bool,
    ) -> DomainResult<Backup> {
        self.read_backup(
            owner,
            selected,
            include_attachments,
            selected.is_none(),
            None,
        )
    }

    fn read_backup(
        &self,
        owner: Uuid,
        selected: Option<&BTreeSet<Uuid>>,
        include_attachments: bool,
        include_linked_goals: bool,
        unreadable: Option<&BTreeSet<(RecordKind, Uuid)>>,
    ) -> DomainResult<Backup> {
        self.read(|data| {
            for project in selected.into_iter().flatten() {
                data.require_project(owner, *project)?;
            }
            let mut history: HashMap<Uuid, Vec<&Event>> = HashMap::new();
            for event in data.events.values() {
                history.entry(event.record).or_default().push(event);
            }
            for events in history.values_mut() {
                events.sort_by_key(|event| event.revision);
            }
            let omitted_work = omitted_work(data, owner, unreadable);
            let mut omissions = BTreeSet::new();
            for id in &omitted_work {
                omissions.insert((RecordKind::Work, *id));
                if data
                    .work_links
                    .get(*id)
                    .is_some_and(|links| !links.links.as_slice().is_empty())
                {
                    omissions.insert((RecordKind::WorkLinks, *id));
                }
            }
            let mut reader = Reader {
                data,
                owner,
                selected,
                include_attachments,
                include_linked_goals,
                history,
                rows: BTreeMap::new(),
                files: Vec::new(),
                omissions,
                omitted_work,
            };
            reader.read_all()?;
            Ok(Backup {
                rows: reader.rows,
                files: reader.files,
                omissions: reader.omissions,
            })
        })
    }

    /// Whether there is any record with this ID, also a deleted one.
    pub fn is_taken(&self, id: Uuid) -> bool {
        self.read(|data| data.require_new_id(id).is_err())
    }

    /// Adds the records of a backup, or puts them in the place of everything the account owns.
    /// `files` has the sealed file of each attachment.
    pub fn restore(
        &self,
        plan: &MergePlan,
        files: &HashMap<Uuid, NewFile>,
        replace: bool,
        exclude_imported_projects: bool,
    ) -> DomainResult<()> {
        self.write(|data| {
            let mut writer = Writer {
                data,
                owner: plan.owner(),
                before: BTreeMap::new(),
                excluded: BTreeSet::new(),
                exclude_imported_projects,
            };
            if replace {
                writer.clear();
            }
            for (_, record) in plan.records() {
                if writer.data.require_new_id(record.id()).is_err() {
                    return Err(conflict());
                }
            }
            writer.write(plan, files)
        })
    }
}
