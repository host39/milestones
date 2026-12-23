//! From the rows of the planning tables to records.

use std::collections::HashMap;

use jiff::Timestamp;
use jiff::civil::Date;
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{
    AppLink, AppLinks, AssistantReply, Attachment, AttachmentFields, AttachmentTarget, Dependency,
    DependencyId, DomainResult, Estimate, FieldOption, FieldType, FieldValue, Goal, Iteration,
    IterationSchedule, Label, LabelAssignment, LabelFields, LabelScope, Presentation, ProjectField,
    ProjectFields, ProjectHeader, ProjectView, Record, Schedule, Shared, StatusUpdate,
    StatusUpdateFields, TableGrouping, TaskDetails, TaskSort, ViewSort, WipLane, WipLimit,
    WorkFields, WorkHeader, WorkParent, WorkScope,
};
use milestones_database::repositories::Tables;
use milestones_device::rows::{
    AttachmentRow, Comment, Concerned, Event, FieldRow, ProjectRow, Totals, ViewRow, WorkRow,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::{Builder, Uuid};

use crate::sealed::plain::{ACTIVITY, PlainRecord, broken, parse};

/// One row, with its columns by name.
#[derive(Clone, Copy)]
struct Row<'a>(&'a Value);

impl<'a> Row<'a> {
    fn text(self, column: &'static str) -> DomainResult<&'a str> {
        self.0[column].as_str().ok_or_else(|| broken(column))
    }

    fn some_text(self, column: &'static str) -> Option<&'a str> {
        self.0[column].as_str()
    }

    fn id(self, column: &'static str) -> DomainResult<Uuid> {
        self.text(column)?.parse().map_err(broken)
    }

    fn some_id(self, column: &'static str) -> DomainResult<Option<Uuid>> {
        self.some_text(column)
            .map(|id| id.parse().map_err(broken))
            .transpose()
    }

    fn number<T: TryFrom<i64>>(self, column: &'static str) -> DomainResult<T> {
        self.some_number(column)?.ok_or_else(|| broken(column))
    }

    fn some_number<T: TryFrom<i64>>(self, column: &'static str) -> DomainResult<Option<T>> {
        self.0[column]
            .as_i64()
            .map(|number| T::try_from(number).map_err(|_| broken(column)))
            .transpose()
    }

    fn flag(self, column: &'static str) -> bool {
        self.0[column].as_bool() == Some(true)
    }

    /// Microseconds.
    fn time(self, column: &'static str) -> DomainResult<Timestamp> {
        self.some_time(column)?.ok_or_else(|| broken(column))
    }

    fn some_time(self, column: &'static str) -> DomainResult<Option<Timestamp>> {
        self.some_number(column)?
            .map(|at| Timestamp::from_microsecond(at).map_err(broken))
            .transpose()
    }

    fn date(self, column: &'static str) -> DomainResult<Date> {
        self.text(column)?.parse().map_err(broken)
    }

    fn some_date(self, column: &'static str) -> DomainResult<Option<Date>> {
        self.some_text(column)
            .map(|date| date.parse().map_err(broken))
            .transpose()
    }

    fn schedule(self, start: &'static str, end: &'static str) -> DomainResult<Schedule> {
        Schedule::new(self.some_date(start)?, self.some_date(end)?).map_err(broken)
    }

    fn color(self) -> DomainResult<Option<[u8; 3]>> {
        let color: Option<u32> = self.some_number("color")?;
        Ok(color.map(|color| {
            let [_, red, green, blue] = color.to_be_bytes();
            [red, green, blue]
        }))
    }

    fn solid_color(self) -> DomainResult<[u8; 3]> {
        self.color()?.ok_or_else(|| broken("color"))
    }

    fn presentation(self, description: &'static str) -> DomainResult<Presentation> {
        Ok(Presentation {
            description: self.text(description)?.to_owned(),
            icon: self.text("icon")?.to_owned(),
            color: self.color()?,
        })
    }

    fn dependency_end(self, id: &'static str, kind: &'static str) -> DomainResult<DependencyId> {
        let id = self.id(id)?;
        match self.text(kind)? {
            "project" => Ok(DependencyId::Project(id)),
            "task" => Ok(DependencyId::Task(id)),
            "subtask" => Ok(DependencyId::Subtask(id)),
            other => Err(broken(other.to_owned())),
        }
    }
}

struct Source<'a> {
    tables: &'a Tables,
    records: HashMap<Uuid, Record>,
    /// The parent of each task and subtask.
    parents: HashMap<Uuid, WorkParent>,
}

/// Rows by the ID in one of their columns.
type Groups<'a> = HashMap<Uuid, Vec<Row<'a>>>;

fn take<'a>(groups: &mut Groups<'a>, id: Uuid) -> Vec<Row<'a>> {
    groups.remove(&id).unwrap_or_default()
}

/// All records, in an order that only depends on their content.
pub(crate) fn read(tables: &Tables) -> DomainResult<Vec<PlainRecord>> {
    let source = Source::new(tables)?;
    let mut records = Vec::new();
    source.goals(&mut records)?;
    source.projects(&mut records)?;
    source.work(&mut records)?;
    source.fields(&mut records)?;
    source.views(&mut records)?;
    source.labels(&mut records)?;
    source.links(&mut records)?;
    source.attachments(&mut records)?;
    source.messages(&mut records)?;
    source.activity(&mut records)?;
    Ok(records)
}

fn push(
    records: &mut Vec<PlainRecord>,
    kind: RecordKind,
    id: Uuid,
    row: &impl Serialize,
) -> DomainResult<()> {
    records.push(PlainRecord {
        kind,
        id,
        content: serde_json::to_value(row).map_err(broken)?,
    });
    Ok(())
}

impl<'a> Source<'a> {
    fn new(tables: &'a Tables) -> DomainResult<Self> {
        let mut source = Self {
            tables,
            records: HashMap::new(),
            parents: HashMap::new(),
        };
        for row in source.rows("records") {
            let record = Record::restore(
                row.id("owner_id")?,
                row.id("id")?,
                row.time("created_at")?,
                row.time("updated_at")?,
                row.number("revision")?,
                row.some_time("deleted_at")?,
            )
            .map_err(broken)?;
            source.records.insert(record.id(), record);
        }
        for row in source.rows("work_items") {
            let project_id = row.id("project_id")?;
            let parent = match row.some_id("parent_id")? {
                None => WorkParent::Project(project_id),
                Some(task_id) => WorkParent::Task {
                    project_id,
                    task_id,
                },
            };
            source.parents.insert(row.id("id")?, parent);
        }
        Ok(source)
    }

    fn rows(&self, table: &'static str) -> impl Iterator<Item = Row<'a>> + use<'a> {
        self.tables
            .get(table)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(Row)
    }

    fn group(&self, table: &'static str, column: &'static str) -> DomainResult<Groups<'a>> {
        let mut groups = Groups::new();
        for row in self.rows(table) {
            groups.entry(row.id(column)?).or_default().push(row);
        }
        Ok(groups)
    }

    fn record(&self, row: Row<'_>) -> DomainResult<Record> {
        let id = row.id("id")?;
        self.records
            .get(&id)
            .copied()
            .ok_or_else(|| broken(format!("no record {id}")))
    }

    fn scope(&self, work: Uuid) -> DomainResult<WorkScope> {
        Ok(WorkScope {
            parent: *self
                .parents
                .get(&work)
                .ok_or_else(|| broken(format!("no work item {work}")))?,
            item_id: work,
        })
    }

    fn goals(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        for row in self.rows("goals") {
            let goal = Goal::restore(
                self.record(row)?,
                row.text("title")?,
                row.presentation("description")?,
                row.number("sort_order")?,
            )
            .map_err(broken)?;
            push(records, RecordKind::Goal, goal.id(), &goal)?;
        }
        Ok(())
    }

    fn projects(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        let mut samples = self.group("project_progress_samples", "project_id")?;
        let mut excluded = self.group("assistant_project_preferences", "project_id")?;
        for row in self.rows("projects") {
            let record = self.record(row)?;
            let fields = ProjectFields {
                title: row.text("title")?.to_owned(),
                presentation: row.presentation("short_description")?,
                readme: row.text("readme")?.to_owned(),
                schedule: row.schedule("start_date", "end_date")?,
                archived: row.flag("archived"),
            };
            let header = ProjectHeader::restore(
                record,
                row.some_id("goal_id")?,
                fields,
                parse(row.text("status")?)?,
            )
            .map_err(broken)?;
            let project = ProjectRow {
                header,
                assistant_excluded: take(&mut excluded, record.id())
                    .iter()
                    .any(|row| row.flag("excluded")),
                samples: take(&mut samples, record.id())
                    .into_iter()
                    .map(|row| {
                        let totals = Totals {
                            done: row.number("done")?,
                            total: row.number("total")?,
                        };
                        Ok((row.text("day")?.to_owned(), totals))
                    })
                    .collect::<DomainResult<_>>()?,
            };
            push(records, RecordKind::Project, record.id(), &project)?;
        }
        Ok(())
    }

    fn work(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        let mut links = self.group("work_links", "work_id")?;
        let mut assignees = self.group("work_assignees", "work_id")?;
        let mut values = self.group("task_field_values", "task_id")?;
        let mut ranks = self.group("view_task_order", "task_id")?;
        for row in self.rows("work_items") {
            let record = self.record(row)?;
            let id = record.id();
            let details = TaskDetails {
                description: row.text("description")?.to_owned(),
                priority: parse(row.text("priority")?)?,
                schedule: row.schedule("start_date", "due_date")?,
                estimate: row.0["estimate_points"]
                    .as_f64()
                    .map(Estimate::new)
                    .transpose()
                    .map_err(broken)?,
                tracked_minutes: row.some_number("tracked_minutes")?,
            };
            let fields = WorkFields {
                title: row.text("title")?.to_owned(),
                details,
                order: row.number("sort_order")?,
            };
            let people = take(&mut assignees, id)
                .into_iter()
                .map(|row| row.id("account_id"))
                .collect::<DomainResult<_>>()?;
            let item = WorkHeader::restore(record, fields, parse(row.text("status")?)?)
                .map_err(broken)?
                .with_assignees(people);
            let mut work = WorkRow::new(self.scope(id)?.parent, item);
            let mut stored = take(&mut links, id);
            stored.sort_by_key(|row| row.0["position"].as_i64());
            for row in stored {
                let link = AppLink::new(
                    parse(row.text("app")?)?,
                    row.text("server")?.to_owned(),
                    row.text("remote_id")?.to_owned(),
                )
                .map_err(broken)?;
                work.links.insert(link).map_err(broken)?;
            }
            for row in take(&mut values, id) {
                work.values.insert(row.id("field_id")?, field_value(row)?);
            }
            for row in take(&mut ranks, id) {
                work.ranks.insert(row.id("view_id")?, row.number("rank")?);
            }
            push(records, RecordKind::Work, id, &work)?;
        }
        Ok(())
    }

    fn fields(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        let mut options = self.group("project_field_options", "field_id")?;
        let mut iterations = self.group("project_field_iterations", "field_id")?;
        for row in self.rows("project_fields") {
            let record = self.record(row)?;
            let field = ProjectField::restore(
                record,
                row.id("project_id")?,
                row.text("title")?,
                parse(row.text("field_type")?)?,
                row.some_text("unit"),
                row.number("sort_order")?,
            )
            .map_err(broken)?;
            let mut stored = take(&mut options, record.id());
            stored.sort_by_key(|row| row.0["sort_order"].as_i64());
            let (retired, live): (Vec<_>, Vec<_>) = stored
                .into_iter()
                .partition(|row| row.0["sort_order"].is_null());
            let mut calendar = take(&mut iterations, record.id())
                .into_iter()
                .map(iteration)
                .collect::<DomainResult<Vec<_>>>()?;
            calendar.sort_by_key(|item| item.ordinal);
            let schedule = row
                .some_number("auto_duration_days")?
                .zip(row.some_number("auto_break_days")?)
                .map(|(duration, pause)| IterationSchedule::new(duration, pause))
                .transpose()
                .map_err(broken)?;
            let field = FieldRow {
                field,
                options: live.into_iter().map(option).collect::<DomainResult<_>>()?,
                retired: retired
                    .into_iter()
                    .map(option)
                    .collect::<DomainResult<_>>()?,
                iterations: calendar,
                schedule,
            };
            push(records, RecordKind::Field, record.id(), &field)?;
        }
        Ok(())
    }

    fn views(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        let mut visible = self.group("view_visible_fields", "view_id")?;
        let mut limits = self.group("board_wip_limits", "view_id")?;
        for row in self.rows("project_views") {
            let record = self.record(row)?;
            let mut sort = Vec::new();
            for (field, direction) in [
                ("sort_field", "sort_direction"),
                ("then_field", "then_direction"),
            ] {
                if let Some((field, direction)) = row.some_text(field).zip(row.some_text(direction))
                {
                    sort.push(TaskSort {
                        field: parse(field)?,
                        direction: parse(direction)?,
                    });
                }
            }
            let shown = take(&mut visible, record.id())
                .into_iter()
                .map(|row| row.id("field_id"))
                .collect::<DomainResult<Vec<_>>>()?;
            let grouping = TableGrouping::parse(row.text("table_grouping")?)
                .ok_or_else(|| broken("table_grouping"))?;
            let widths =
                serde_json::from_value(row.0["table_column_widths"].clone()).map_err(broken)?;
            let columns = serde_json::from_value(row.0["table_columns"].clone()).map_err(broken)?;
            let view = ProjectView::restore(
                record,
                row.id("project_id")?,
                row.text("title")?,
                parse(row.text("layout")?)?,
                row.text("task_filter")?,
                ViewSort::new(sort).map_err(broken)?,
                row.number("sort_order")?,
            )
            .and_then(|view| view.restore_visible_fields(shown))
            .and_then(|view| view.restore_board_column(row.some_id("board_column_field_id")?))
            .and_then(|view| view.restore_board_swimlane(parse(row.text("board_swimlane")?)?))
            .and_then(|view| view.restore_table_grouping(grouping))
            .and_then(|view| view.restore_table_column_widths(widths))
            .and_then(|view| view.restore_table_columns(columns))
            .and_then(|view| {
                view.restore_roadmap_dates(
                    row.some_id("roadmap_start_field_id")?,
                    row.some_id("roadmap_end_field_id")?,
                )
            })
            .map_err(broken)?;
            let mut limits = take(&mut limits, record.id())
                .into_iter()
                .map(|row| {
                    let lane = WipLane::from_key(row.text("lane_kind")?, row.id("lane_id")?)
                        .ok_or_else(|| broken("lane_kind"))?;
                    Ok(WipLimit {
                        lane,
                        max_items: row.number("max_items")?,
                    })
                })
                .collect::<DomainResult<Vec<_>>>()?;
            WipLimit::validate(&mut limits).map_err(broken)?;
            push(
                records,
                RecordKind::View,
                record.id(),
                &ViewRow { view, limits },
            )?;
        }
        Ok(())
    }

    fn labels(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        for row in self.rows("labels") {
            let mut links = AppLinks::default();
            let stored: Vec<[String; 3]> =
                serde_json::from_value(row.0["label_links"].clone()).map_err(broken)?;
            for [app, server, id] in stored {
                let link = AppLink::new(parse(&app)?, server, id).map_err(broken)?;
                links.insert(link).map_err(broken)?;
            }
            let label = Label::restore_with_links(
                self.record(row)?,
                row.some_id("project_id")?
                    .map_or(LabelScope::Shared, LabelScope::Project),
                LabelFields {
                    name: row.text("name")?.to_owned(),
                    description: row.text("description")?.to_owned(),
                    color: row.solid_color()?,
                },
                links,
            )
            .map_err(broken)?;
            push(records, RecordKind::Label, label.id(), &label)?;
        }
        Ok(())
    }

    fn links(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        for row in self.rows("label_assignments") {
            let assignment = LabelAssignment::new(
                self.record(row)?,
                self.scope(row.id("work_id")?)?,
                row.id("label_id")?,
            );
            push(
                records,
                RecordKind::LabelAssignment,
                assignment.id(),
                &assignment,
            )?;
        }
        for row in self.rows("dependencies") {
            let record = self.record(row)?;
            let dependency = Dependency::restore(
                record,
                row.dependency_end("blocker_id", "blocker_kind")?,
                row.dependency_end("blocked_id", "blocked_kind")?,
            )
            .map_err(broken)?;
            push(records, RecordKind::Dependency, record.id(), &dependency)?;
        }
        Ok(())
    }

    fn attachments(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        for row in self.rows("attachments") {
            let record = self.record(row)?;
            // Its file is gone.
            if record.is_deleted() {
                continue;
            }
            let target = match (row.some_id("goal_id")?, row.some_id("work_id")?) {
                (Some(goal), _) => AttachmentTarget::Goal(goal),
                (None, Some(work)) if self.scope(work)?.parent.task_id().is_some() => {
                    AttachmentTarget::Subtask(work)
                }
                (None, Some(work)) => AttachmentTarget::Task(work),
                (None, None) => return Err(broken("work_id")),
            };
            let item = Attachment::restore_stored(
                record,
                target,
                AttachmentFields {
                    file_name: row.text("file_name")?.to_owned(),
                    media_type: row.text("media_type")?.to_owned(),
                    byte_size: row.number("byte_size")?,
                },
                row.id("file_id")?,
            )
            .map_err(broken)?;
            push(
                records,
                RecordKind::Attachment,
                record.id(),
                &AttachmentRow { item, key: None },
            )?;
        }
        Ok(())
    }

    fn messages(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        for row in self.rows("task_comments") {
            let comment = Comment {
                id: row.id("id")?,
                task: row.id("task_id")?,
                author: row.id("author_id")?,
                body: row.text("body")?.to_owned(),
                created_at: row.time("created_at")?,
                concerned: Concerned::default(),
            };
            push(records, RecordKind::Comment, comment.id, &comment)?;
        }
        for row in self.rows("status_updates") {
            let target = row.id("record_id")?;
            let update = StatusUpdate {
                id: row.id("id")?,
                target: match row.text("kind")? {
                    "goal" => Shared::Goal(target),
                    _ => Shared::Project(target),
                },
                author: row.id("author_id")?,
                fields: StatusUpdateFields {
                    state: parse(row.text("state")?)?,
                    note: row.text("note")?.to_owned(),
                    schedule: row.schedule("start_date", "target_date")?,
                },
                created_at: row.time("created_at")?,
                edited_at: row.some_time("edited_at")?,
            };
            push(records, RecordKind::StatusUpdate, update.id, &update)?;
        }
        for row in self.rows("assistant_replies") {
            let chat = AssistantReply {
                id: row.id("id")?,
                created_at: row.text("created_at")?.parse().map_err(broken)?,
                prompt: row.text("prompt")?.to_owned(),
                reply: row.text("reply")?.to_owned(),
            };
            push(records, RecordKind::Chat, chat.id, &chat)?;
        }
        Ok(())
    }

    fn activity(&self, records: &mut Vec<PlainRecord>) -> DomainResult<()> {
        for row in self.rows("record_activity") {
            let event = Event {
                record: row.id("record_id")?,
                revision: row.number("revision")?,
                actor: row.id("user_id")?,
                at: row.time("occurred_at")?,
                source: row.some_text("source").map(parse).transpose()?,
                fields: ACTIVITY
                    .iter()
                    .filter(|(column, _)| row.flag(column))
                    .map(|(_, name)| (*name).to_owned())
                    .collect(),
                concerned: Concerned::default(),
            };
            push(records, RecordKind::Activity, event_id(&event), &event)?;
        }
        Ok(())
    }
}

/// The table has no ID for an entry. This one is the same each time it is read.
fn event_id(event: &Event) -> Uuid {
    let mut hash = Sha256::new();
    hash.update(event.record);
    hash.update(event.revision.to_be_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash.finalize()[..16]);
    Builder::from_custom_bytes(bytes).into_uuid()
}

fn field_value(row: Row<'_>) -> DomainResult<FieldValue> {
    let value = match parse(row.text("field_type")?)? {
        FieldType::Text => FieldValue::Text(row.text("text_value")?.to_owned()),
        FieldType::Number => FieldValue::Number(
            row.0["number_value"]
                .as_f64()
                .ok_or_else(|| broken("number_value"))?,
        ),
        FieldType::Date => FieldValue::Date(row.date("date_value")?),
        FieldType::SingleSelect => FieldValue::SingleSelect(row.id("option_id")?),
        FieldType::Iteration => FieldValue::Iteration(row.id("iteration_id")?),
    };
    Ok(value)
}

fn option(row: Row<'_>) -> DomainResult<FieldOption> {
    Ok(FieldOption {
        id: row.id("id")?,
        name: row.text("name")?.to_owned(),
        color: row.solid_color()?,
        description: row.text("description")?.to_owned(),
    })
}

fn iteration(row: Row<'_>) -> DomainResult<Iteration> {
    Ok(Iteration {
        id: row.id("id")?,
        ordinal: row.number("ordinal")?,
        first_date: row.date("first_date")?,
        last_date: row.date("last_date")?,
        duration_days: row.number("duration_days")?,
        name: row.some_text("name").map(str::to_owned),
    })
}
