//! From records to the rows of the planning tables. A device sent these records, so everything
//! passes the constructors of the domain again and belongs to `owner`, whatever it says.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use jiff::civil::Date;
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{
    AppLink, AppLinks, AssistantReply, Attachment, AttachmentFields, AttachmentTarget, Dependency,
    DependencyId, DomainError, DomainResult, Estimate, FieldValue, Goal, Iteration,
    IterationSchedule, Label, LabelAssignment, LabelFields, LabelScope, ProjectField,
    ProjectHeader, ProjectView, Record, Schedule, StatusUpdate, StatusUpdateFields, ViewSort,
    WipLimit, WorkHeader, WorkParent, title_key, validate_label_links,
};
use milestones_database::repositories::Tables;
use milestones_device::rows::{
    AttachmentRow, Comment, Event, FieldRow, ProgressRow, ProjectRow, ViewRow, WorkRow, name,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::sealed::plain::{ACTIVITY, PlainRecord};

struct Target<'a> {
    owner: Uuid,
    /// One clock for the conversion so the records and their history stay consistent.
    now: Timestamp,
    tables: Tables,
    /// The parent of each task and subtask.
    parents: &'a HashMap<Uuid, WorkParent>,
    /// The project of each field, view and label.
    kinds: &'a HashMap<Uuid, &'static str>,
    live_goals: HashSet<Uuid>,
    attachment_goals: HashSet<Uuid>,
}

fn unusable(error: impl std::fmt::Display) -> DomainError {
    DomainError::validation(format!("A record cannot be read: {error}")).with_field("records")
}

fn content<T: DeserializeOwned>(record: &PlainRecord) -> DomainResult<T> {
    T::deserialize(&record.content).map_err(unusable)
}

/// The rows of all tables for `records`.
pub(crate) fn write(owner: Uuid, records: &[PlainRecord]) -> DomainResult<Tables> {
    let mut work = Vec::new();
    let mut links = HashMap::<Uuid, AppLinks>::new();
    let mut progress = HashMap::<Uuid, ProgressRow>::new();
    let mut parents = HashMap::new();
    let mut kinds = HashMap::new();
    for record in records {
        match record.kind {
            RecordKind::Work => {
                let row: WorkRow = content(record)?;
                parents.insert(row.id(), row.parent);
                kinds.insert(row.id(), if row.is_task() { "task" } else { "subtask" });
                work.push(row);
            }
            RecordKind::Goal => {
                kinds.insert(record.id, "goal");
            }
            RecordKind::Project => {
                kinds.insert(record.id, "project");
            }
            RecordKind::Progress => {
                progress.insert(record.id, content(record)?);
            }
            _ => {}
        }
    }
    let mut target = Target {
        owner,
        now: Timestamp::now(),
        tables: Tables::new(),
        parents: &parents,
        kinds: &kinds,
        live_goals: HashSet::new(),
        attachment_goals: HashSet::new(),
    };
    // The database looks these up even when there are none.
    for table in [
        "records",
        "goals",
        "projects",
        "work_items",
        "labels",
        "attachments",
    ] {
        target.tables.insert(table, Vec::new());
    }
    for record in records {
        match record.kind {
            // The server has its own notification settings.
            RecordKind::Work | RecordKind::Progress | RecordKind::Inbox => {}
            RecordKind::WorkLinks => {
                links.insert(record.id, content(record)?);
            }
            RecordKind::Goal => target.goal(&content(record)?)?,
            RecordKind::Project => {
                let mut row: ProjectRow = content(record)?;
                if let Some(progress) = progress.get(&record.id) {
                    row.advance_to(*progress)?;
                }
                target.project(&row)?;
            }
            RecordKind::Field => target.field(&content(record)?)?,
            RecordKind::View => target.view(content(record)?)?,
            RecordKind::Label => target.label(&content(record)?)?,
            RecordKind::LabelAssignment => target.assignment(&content(record)?)?,
            RecordKind::Dependency => target.dependency(&content(record)?)?,
            RecordKind::Attachment => target.attachment(&content(record)?)?,
            RecordKind::Comment => target.comment(&content(record)?)?,
            RecordKind::StatusUpdate => target.status_update(content(record)?)?,
            RecordKind::Activity => target.event(&content(record)?)?,
            RecordKind::Chat => target.chat(&content(record)?),
        }
    }
    for mut row in work {
        if let Some(private) = links.remove(&row.id()) {
            row.links = private;
        }
        target.work(&row)?;
    }
    if !links.is_empty() {
        return Err(unusable("An app link has no task."));
    }
    if !target.attachment_goals.is_subset(&target.live_goals) {
        return Err(DomainError::business_rule(
            "Some files belong to missing or deleted goals. Keep encryption on until you recover those files.",
            "ATTACHMENTS_ORPHANED",
        ));
    }
    Ok(target.tables)
}

fn color([red, green, blue]: [u8; 3]) -> i32 {
    i32::from_be_bytes([0, red, green, blue])
}

impl Target<'_> {
    fn push(&mut self, table: &'static str, mut row: Value) {
        row["owner_id"] = json!(self.owner);
        self.tables.entry(table).or_default().push(row);
    }

    fn record(&mut self, record: &Record, kind: &'static str) -> DomainResult<Record> {
        let record = Record::restore(
            self.owner,
            record.id(),
            record.created_at(),
            record.updated_at(),
            record.revision(),
            record.deleted_at(),
        )?;
        self.push(
            "records",
            json!({
                "id": record.id(),
                "kind": kind,
                "created_at": record.created_at().min(self.now).as_microsecond(),
                "updated_at": record.updated_at().min(self.now).as_microsecond(),
                "deleted_at": record.deleted_at().map(|time| time.min(self.now).as_microsecond()),
                "revision": record.revision(),
                "revision_base": 0,
                "retired": false,
            }),
        );
        Ok(record)
    }

    fn parent(&self, work: Uuid) -> DomainResult<WorkParent> {
        self.parents
            .get(&work)
            .copied()
            .ok_or_else(|| unusable("its task is missing"))
    }

    fn kind(&self, id: Uuid) -> DomainResult<&'static str> {
        self.kinds
            .get(&id)
            .copied()
            .ok_or_else(|| unusable("what it belongs to is missing"))
    }

    fn goal(&mut self, goal: &Goal) -> DomainResult<()> {
        let record = self.record(goal.record(), "goal")?;
        if !record.is_deleted() {
            self.live_goals.insert(record.id());
        }
        let goal = Goal::restore(
            record,
            goal.title(),
            goal.presentation().clone(),
            goal.order(),
        )?;
        let fields = goal.presentation();
        self.push(
            "goals",
            json!({
                "id": goal.id(),
                "kind": "goal",
                "sort_order": goal.order(),
                "color": fields.color.map(color),
                "title": goal.title(),
                "description": fields.description,
                "icon": fields.icon,
            }),
        );
        Ok(())
    }

    fn project(&mut self, row: &ProjectRow) -> DomainResult<()> {
        let record = self.record(row.record(), "project")?;
        let header = ProjectHeader::restore(
            record,
            row.header.goal_id(),
            row.header.fields().clone(),
            row.header.status(),
        )?;
        let fields = header.fields();
        self.push(
            "projects",
            json!({
                "id": record.id(),
                "kind": "project",
                "goal_id": header.goal_id(),
                "color": fields.presentation.color.map(color),
                "start_date": fields.schedule.start(),
                "end_date": fields.schedule.end(),
                "archived": fields.archived,
                "title": fields.title,
                "short_description": fields.presentation.description,
                "readme": fields.readme,
                "icon": fields.presentation.icon,
                "status": name(header.status())?,
            }),
        );
        if row.assistant_excluded {
            self.push(
                "assistant_project_preferences",
                json!({"project_id": record.id(), "project_kind": "project", "excluded": true}),
            );
        }
        for (day, totals) in &row.samples {
            let day: Date = day.parse().map_err(unusable)?;
            self.push(
                "project_progress_samples",
                json!({
                    "project_id": record.id(),
                    "day": day,
                    "done": totals.done,
                    "total": totals.total,
                }),
            );
        }
        Ok(())
    }

    fn work(&mut self, row: &WorkRow) -> DomainResult<()> {
        let kind = if row.is_task() { "task" } else { "subtask" };
        let record = self.record(row.record(), kind)?;
        let item = WorkHeader::restore(record, row.item.fields().clone(), row.item.status())?;
        let (id, project) = (record.id(), row.parent.project_id());
        let fields = item.fields();
        let details = &fields.details;
        let estimate = details
            .estimate
            .map(|estimate| Estimate::new(estimate.points()))
            .transpose()?;
        let schedule = Schedule::new(details.schedule.start(), details.schedule.end())?;
        self.push(
            "work_items",
            json!({
                "id": id,
                "project_id": project,
                "parent_id": row.parent.task_id(),
                "parent_kind": "task",
                "kind": kind,
                "estimate_points": estimate.map(Estimate::points),
                "tracked_minutes": details.tracked_minutes,
                "sort_order": fields.order,
                "start_date": schedule.start(),
                "due_date": schedule.end(),
                "title": fields.title,
                "title_key": title_key(&fields.title),
                "description": details.description,
                "status": name(item.status())?,
                "priority": name(details.priority)?,
            }),
        );
        for account in row.item.assignees() {
            self.push(
                "work_assignees",
                json!({"project_id": project, "work_id": id, "account_id": account, "kind": kind}),
            );
        }
        for (position, link) in row.links.as_slice().iter().enumerate() {
            let link = AppLink::new(link.app(), link.server().to_owned(), link.id().to_owned())?;
            self.push(
                "work_links",
                json!({
                    "project_id": project,
                    "work_id": id,
                    "kind": kind,
                    "position": position,
                    "app": link.app().as_str(),
                    "server": link.server(),
                    "remote_id": link.id(),
                }),
            );
        }
        for (field, value) in &row.values {
            let field_type = value.validate()?;
            let mut stored = json!({
                "project_id": project,
                "task_id": id,
                "task_kind": "task",
                "field_id": field,
                "field_type": name(field_type)?,
            });
            match value {
                FieldValue::Text(text) => stored["text_value"] = json!(text),
                FieldValue::Number(number) => stored["number_value"] = json!(number),
                FieldValue::Date(date) => stored["date_value"] = json!(date),
                FieldValue::SingleSelect(id) => stored["option_id"] = json!(id),
                FieldValue::Iteration(id) => stored["iteration_id"] = json!(id),
            }
            self.push("task_field_values", stored);
        }
        for (view, rank) in &row.ranks {
            self.push(
                "view_task_order",
                json!({
                    "project_id": project,
                    "view_id": view,
                    "task_id": id,
                    "task_kind": "task",
                    "rank": rank,
                }),
            );
        }
        Ok(())
    }

    fn field(&mut self, row: &FieldRow) -> DomainResult<()> {
        let field = &row.field;
        let record = self.record(field.record(), "project_field")?;
        let field = ProjectField::restore(
            record,
            field.project_id(),
            field.title(),
            field.field_type(),
            field.unit(),
            field.order(),
        )?;
        let (id, project) = (record.id(), field.project_id());
        self.push(
            "project_fields",
            json!({
                "id": id,
                "project_id": project,
                "kind": "project_field",
                "sort_order": field.order(),
                "auto_duration_days": row.schedule.map(IterationSchedule::duration_days),
                "auto_break_days": row.schedule.map(IterationSchedule::break_days),
                "title": field.title(),
                "field_type": name(field.field_type())?,
                "unit": field.unit(),
            }),
        );
        let live = row.options.iter().enumerate();
        let live = live.map(|(order, option)| (Some(order), option));
        for (order, option) in live.chain(row.retired.iter().map(|option| (None, option))) {
            option.validate()?;
            self.push(
                "project_field_options",
                json!({
                    "project_id": project,
                    "field_id": id,
                    "id": option.id,
                    "field_type": "single_select",
                    "sort_order": order,
                    "color": color(option.color),
                    "name": option.name,
                    "description": option.description,
                }),
            );
        }
        let mut previous: Option<&Iteration> = None;
        for iteration in &row.iterations {
            if !iteration.follows(previous) {
                return Err(unusable("its iterations do not follow each other"));
            }
            self.push(
                "project_field_iterations",
                json!({
                    "project_id": project,
                    "field_id": id,
                    "id": iteration.id,
                    "field_type": "iteration",
                    "ordinal": iteration.ordinal,
                    "duration_days": iteration.duration_days,
                    "first_date": iteration.first_date,
                    "last_date": iteration.last_date,
                    "previous_end": previous.map(|item| item.last_date),
                    "name": iteration.name,
                }),
            );
            previous = Some(iteration);
        }
        Ok(())
    }

    fn view(&mut self, row: ViewRow) -> DomainResult<()> {
        let ViewRow { view, mut limits } = row;
        let record = self.record(view.record(), "project_view")?;
        let view = ProjectView::restore(
            record,
            view.project_id(),
            view.title(),
            view.layout(),
            view.filter(),
            ViewSort::new(view.sort().levels().to_vec())?,
            view.order(),
        )?
        .restore_visible_fields(view.visible_field_ids().to_vec())?
        .restore_board_column(view.board_column_field_id())?
        .restore_board_swimlane(view.board_swimlane())?
        .restore_table_grouping(view.table_grouping())?
        .restore_table_column_widths(view.table_column_widths().clone())?
        .restore_table_columns(view.table_columns().to_vec())?
        .restore_roadmap_dates(view.roadmap_start_field_id(), view.roadmap_end_field_id())?;
        let (id, project) = (record.id(), view.project_id());
        let mut stored = Map::new();
        for (level, field, direction) in [
            (0, "sort_field", "sort_direction"),
            (1, "then_field", "then_direction"),
        ] {
            if let Some(sort) = view.sort().levels().get(level) {
                stored.insert(field.to_owned(), json!(name(sort.field)?));
                stored.insert(direction.to_owned(), json!(name(sort.direction)?));
            }
        }
        let mut stored = Value::Object(stored);
        for (column, value) in [
            ("id", json!(id)),
            ("project_id", json!(project)),
            ("kind", json!("project_view")),
            ("sort_order", json!(view.order())),
            ("board_column_field_id", json!(view.board_column_field_id())),
            (
                "roadmap_start_field_id",
                json!(view.roadmap_start_field_id()),
            ),
            ("roadmap_end_field_id", json!(view.roadmap_end_field_id())),
            ("title", json!(view.title())),
            ("layout", json!(name(view.layout())?)),
            ("board_swimlane", json!(name(view.board_swimlane())?)),
            ("task_filter", json!(view.filter())),
            ("table_grouping", json!(view.table_grouping().as_str())),
            ("table_column_widths", json!(view.table_column_widths())),
            ("table_columns", json!(view.table_columns())),
        ] {
            stored[column] = value;
        }
        self.push("project_views", stored);
        for field in view.visible_field_ids() {
            self.push(
                "view_visible_fields",
                json!({"project_id": project, "view_id": id, "field_id": field}),
            );
        }
        WipLimit::validate(&mut limits)?;
        for limit in limits {
            let (kind, lane) = limit.lane.key();
            self.push(
                "board_wip_limits",
                json!({
                    "project_id": project,
                    "view_id": id,
                    "lane_id": lane,
                    "lane_kind": kind,
                    "max_items": limit.max_items,
                }),
            );
        }
        Ok(())
    }

    fn label(&mut self, label: &Label) -> DomainResult<()> {
        let record = self.record(label.record(), "label")?;
        validate_label_links(label.links())?;
        let label = Label::restore_with_links(
            record,
            label.scope(),
            LabelFields {
                name: label.name().to_owned(),
                description: label.description().to_owned(),
                color: label.color(),
            },
            label.links().clone(),
        )?;
        let links: Vec<[&str; 3]> = label
            .links()
            .as_slice()
            .iter()
            .map(|link| [link.app().as_str(), link.server(), link.id()])
            .collect();
        self.push(
            "labels",
            json!({
                "id": label.id(),
                "project_id": match label.scope() {
                    LabelScope::Shared => None,
                    LabelScope::Project(id) => Some(id),
                },
                "kind": "label",
                "color": color(label.color()),
                "name": label.name(),
                "description": label.description(),
                "label_links": links,
            }),
        );
        Ok(())
    }

    fn assignment(&mut self, assignment: &LabelAssignment) -> DomainResult<()> {
        let record = self.record(assignment.record(), "label_assignment")?;
        let work = assignment.scope().item_id;
        self.push(
            "label_assignments",
            json!({
                "id": record.id(),
                "project_id": self.parent(work)?.project_id(),
                "work_id": work,
                "label_id": assignment.label_id(),
                "active": !record.is_deleted(),
                "kind": "label_assignment",
                "work_kind": self.kind(work)?,
            }),
        );
        Ok(())
    }

    fn dependency(&mut self, dependency: &Dependency) -> DomainResult<()> {
        let record = self.record(dependency.record(), "dependency")?;
        let end = |end: DependencyId| match end {
            DependencyId::Project(id) => (id, "project"),
            DependencyId::Task(id) => (id, "task"),
            DependencyId::Subtask(id) => (id, "subtask"),
        };
        let dependency = Dependency::restore(record, dependency.blocker(), dependency.blocked())?;
        let (blocker, blocker_kind) = end(dependency.blocker());
        let (blocked, blocked_kind) = end(dependency.blocked());
        self.push(
            "dependencies",
            json!({
                "id": record.id(),
                "blocker_id": blocker,
                "blocked_id": blocked,
                "active": !record.is_deleted(),
                "kind": "dependency",
                "blocker_kind": blocker_kind,
                "blocked_kind": blocked_kind,
            }),
        );
        Ok(())
    }

    fn attachment(&mut self, row: &AttachmentRow) -> DomainResult<()> {
        let item = &row.item;
        // Its file is gone.
        if item.record().is_deleted() {
            return Ok(());
        }
        let record = self.record(item.record(), "attachment")?;
        let item = Attachment::restore_stored(
            record,
            item.target(),
            AttachmentFields {
                file_name: item.file_name().to_owned(),
                media_type: item.media_type().to_owned(),
                byte_size: item.byte_size(),
            },
            item.file_id(),
        )?;
        let (goal, work) = match item.target() {
            AttachmentTarget::Goal(id) => {
                self.attachment_goals.insert(id);
                (Some(id), None)
            }
            AttachmentTarget::Task(id) | AttachmentTarget::Subtask(id) => (None, Some(id)),
        };
        let project = work
            .map(|work| self.parent(work))
            .transpose()?
            .map(WorkParent::project_id);
        self.push(
            "attachments",
            json!({
                "id": record.id(),
                "kind": "attachment",
                "goal_id": goal,
                "project_id": project,
                "work_id": work,
                "work_kind": work.map(|work| self.kind(work)).transpose()?,
                "file_id": item.file_id(),
                "byte_size": item.byte_size(),
                "file_name": item.file_name(),
                "media_type": item.media_type(),
            }),
        );
        Ok(())
    }

    fn comment(&mut self, comment: &Comment) -> DomainResult<()> {
        self.push(
            "task_comments",
            json!({
                "id": comment.id,
                "project_id": self.parent(comment.task)?.project_id(),
                "task_id": comment.task,
                "task_kind": "task",
                "author_id": comment.author,
                "created_at": comment.created_at.min(self.now).as_microsecond(),
                "body": message(&comment.body)?,
            }),
        );
        Ok(())
    }

    fn status_update(&mut self, update: StatusUpdate) -> DomainResult<()> {
        let StatusUpdateFields {
            state,
            note,
            schedule,
        } = update.fields;
        let schedule = Schedule::new(schedule.start(), schedule.end())?;
        self.push(
            "status_updates",
            json!({
                "id": update.id,
                "record_id": update.target.id(),
                "author_id": update.author,
                "kind": update.target.kind(),
                "created_at": update.created_at.min(self.now).as_microsecond(),
                "edited_at": update.edited_at.map(|time| time.min(self.now).as_microsecond()),
                "start_date": schedule.start(),
                "target_date": schedule.end(),
                "state": state.as_str(),
                "note": message(&note)?,
            }),
        );
        Ok(())
    }

    fn event(&mut self, event: &Event) -> DomainResult<()> {
        let mut row = json!({
            "revision": event.revision,
            "occurred_at": event.at.min(self.now).as_microsecond(),
            "record_id": event.record,
            "user_id": event.actor,
            "kind": self.kind(event.record)?,
            "source": event.source.map(milestones_core::ActivitySource::as_str),
        });
        for (column, name) in ACTIVITY {
            row[column] = json!(event.fields.iter().any(|field| field == name));
        }
        self.push("record_activity", row);
        Ok(())
    }

    fn chat(&mut self, chat: &AssistantReply) {
        self.push(
            "assistant_replies",
            json!({
                "id": chat.id,
                "created_at": chat.created_at.min(self.now),
                "prompt": chat.prompt,
                "reply": chat.reply,
            }),
        );
    }
}

/// What people write to each other, without control characters.
fn message(text: &str) -> DomainResult<String> {
    milestones_core::message(text).ok_or_else(|| unusable("its text is too long"))
}
