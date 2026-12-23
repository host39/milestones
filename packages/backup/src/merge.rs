//! A merge must consume every collection. Reuse the exact, duplicate-free
//! preview validation before constructing any domain entities.
use std::collections::BTreeMap;
use std::io::{Read, Seek};

use jiff::civil::Date;
use milestones_core::{
    ActivitySource, Attachment, AttachmentFields, AttachmentScope, BackupEvent, BackupField,
    BackupRank, BackupTombstone, BackupWipLimit, Dependency, DependencyId, Estimate, FieldOption,
    Goal, Label, LabelAssignment, LabelFields, LabelScope, MergeDraft, MergePlan, Presentation,
    Priority, ProjectField, ProjectFields, ProjectHeader, ProjectStatus, ProjectView, Record,
    Schedule, SortDirection, TaskDetails, TaskSort, TaskSortField, TaskStatus, ViewLayout,
    ViewSort, WorkFields, WorkHeader, WorkParent, WorkScope,
};
use serde_json::Value;
use uuid::Uuid;

use crate::data::{COLLECTIONS, Fields, id};
use crate::fields::{
    append_link, kind, parse_column_widths, parse_iteration, parse_label_links, parse_schedule,
    parse_swimlane, parse_table_columns, parse_table_grouping, parse_value, parse_wip,
};
use crate::{Preview, PreviewError as Error, checked};

type Row = BTreeMap<String, Value>;

/// Checks the whole archive. `stage` answers where to put the file of an attachment, if anywhere.
pub fn plan(
    input: impl Read + Seek,
    owner: Uuid,
    stage: impl FnMut(Uuid, u64) -> Result<Option<std::fs::File>, Error>,
) -> Result<(Preview, MergePlan), Error> {
    let (summary, counts, bytes) = checked(input, stage)?;
    let supported = [
        "goals",
        "projects",
        "fields",
        "fieldOptions",
        "fieldIterations",
        "fieldValues",
        "views",
        "viewVisibleFields",
        "viewWipLimits",
        "tasks",
        "workLinks",
        "viewTaskOrder",
        "activity",
        "tombstones",
        "labels",
        "labelAssignments",
        "dependencies",
        "attachments",
    ];
    let mut total = 0;
    for (name, count) in counts.0 {
        let count = count.as_u64().ok_or(Error::Data)?;
        if count > 0 && !supported.contains(&name.as_str()) {
            return Err(Error::Unsupported);
        }
        total += count;
    }
    // Unlike streaming preview, the additive transaction retains its typed
    // working set and creates search documents for the imported text.
    if total > 10_000 || bytes.len() > 16 * 1024 * 1024 {
        return Err(Error::Limit);
    }
    let mut rows: BTreeMap<String, Vec<Fields>> =
        serde_json::from_slice(&bytes).map_err(|_| Error::Data)?;
    drop(bytes);
    let mut draft = MergeDraft::default();
    // The schema orders work before assignments, regardless of JSON key order.
    let mut parents = BTreeMap::new();
    let mut visible = BTreeMap::<Uuid, Vec<Uuid>>::new();
    for &(name, _) in COLLECTIONS {
        for Fields(row) in rows.remove(name).ok_or(Error::Data)? {
            // Match the API's planning input bound before search tokenization.
            if row
                .values()
                .any(|value| value.as_str().is_some_and(|s| s.len() > 64 * 1024))
            {
                return Err(Error::Limit);
            }
            if name == "viewVisibleFields" {
                let field = row["fieldId"].as_str().and_then(id).ok_or(Error::Data)?;
                let view = row["viewId"].as_str().and_then(id).ok_or(Error::Data)?;
                visible.entry(view).or_default().push(field);
            } else {
                append(&mut draft, owner, name, &row, &mut parents).ok_or(Error::Data)?;
            }
        }
    }
    draft.views = draft
        .views
        .into_iter()
        .map(|view| {
            let fields = visible.remove(&view.id()).unwrap_or_default();
            view.restore_visible_fields(fields).map_err(|_| Error::Data)
        })
        .collect::<Result<_, _>>()?;
    if !visible.is_empty() {
        return Err(Error::Data);
    }
    Ok((summary, draft.validate(owner).ok_or(Error::Data)?))
}

fn append(
    draft: &mut MergeDraft,
    owner: Uuid,
    name: &str,
    row: &Row,
    parents: &mut BTreeMap<Uuid, WorkParent>,
) -> Option<()> {
    match name {
        "goals" => draft.goals.push(
            Goal::restore(
                header(owner, row)?,
                title(row)?,
                presentation(row, "description")?,
                order(row)?,
            )
            .ok()?,
        ),
        "projects" => draft.projects.push(project(owner, row)?),
        "fields" => {
            let definition = field(owner, row)?;
            if draft
                .fields
                .insert(
                    definition.id(),
                    BackupField {
                        schedule: parse_schedule(row)?,
                        definition,
                        options: Vec::new(),
                        iterations: Vec::new(),
                        values: BTreeMap::new(),
                    },
                )
                .is_some()
            {
                return None;
            }
        }
        "fieldOptions" | "fieldIterations" | "fieldValues" => {
            let field = draft.fields.get_mut(&id(row["fieldId"].as_str()?)?)?;
            field_data(field, name, row)?;
        }
        "views" => draft.views.push(view(owner, row)?),
        "viewWipLimits" => draft.wip_limits.push(BackupWipLimit {
            project: id(row["projectId"].as_str()?)?,
            view: id(row["viewId"].as_str()?)?,
            limit: parse_wip(row)?,
        }),
        "tasks" => {
            let (parent, item) = work(owner, row)?;
            parents.insert(item.id(), parent);
            draft.work.push((parent, item));
        }
        "workLinks" => {
            let scope = work_scope(row, parents)?;
            append_link(draft.work_links.entry(scope.item_id).or_default(), row)?;
        }
        "labels" => draft.labels.push(label(owner, row)?),
        "labelAssignments" => draft.assignments.push(assignment(owner, row, parents)?),
        "dependencies" => draft.dependencies.push(
            Dependency::restore(
                header(owner, row)?,
                endpoint(&row["blockerId"], &row["blockerKind"])?,
                endpoint(&row["blockedId"], &row["blockedKind"])?,
            )
            .ok()?,
        ),
        "viewTaskOrder" => draft.ranks.push(BackupRank {
            project: id(row["projectId"].as_str()?)?,
            view: id(row["viewId"].as_str()?)?,
            task: id(row["taskId"].as_str()?)?,
            rank: number(&row["rank"])?,
        }),
        "attachments" => draft.attachments.push(attachment(owner, row, parents)?),
        "tombstones" => draft.tombstones.push(tombstone(owner, row)?),
        "activity" => draft.history.push(event(row)?),
        _ => return None,
    }
    Some(())
}

fn field(owner: Uuid, row: &Row) -> Option<ProjectField> {
    let unit = row["unit"].as_str();
    if unit.is_some_and(|s| s.trim() != s) {
        return None;
    }
    ProjectField::restore(
        header(owner, row)?,
        id(row["projectId"].as_str()?)?,
        title(row)?,
        kind(row)?,
        unit,
        order(row)?,
    )
    .ok()
}

fn field_data(field: &mut BackupField, name: &str, row: &Row) -> Option<()> {
    if id(row["projectId"].as_str()?)? != field.definition.project_id()
        || kind(row)? != field.definition.field_type()
    {
        return None;
    }
    match name {
        "fieldOptions" => {
            if order(row)? as usize != field.options.len() {
                return None;
            }
            field.options.push(FieldOption {
                id: id(row["id"].as_str()?)?,
                name: row["name"].as_str()?.to_owned(),
                description: row["description"].as_str()?.to_owned(),
                color: rgb(&row["color"])?,
            });
        }
        "fieldIterations" => field.iterations.push(parse_iteration(row)?),
        "fieldValues" => {
            let task = id(row["taskId"].as_str()?)?;
            let value = parse_value(row, field.definition.field_type())?;
            if field.values.insert(task, value).is_some() {
                return None;
            }
        }
        _ => return None,
    }
    Some(())
}

fn label(owner: Uuid, row: &Row) -> Option<Label> {
    let scope = match row["projectId"].as_str() {
        Some(value) => LabelScope::Project(id(value)?),
        None => LabelScope::Shared,
    };
    let name = row["name"].as_str()?;
    if name.trim() != name {
        return None;
    }
    let links = match row.get("labelLinks") {
        Some(value) => parse_label_links(value)?,
        None => Default::default(),
    };
    Label::restore_with_links(
        header(owner, row)?,
        scope,
        LabelFields {
            name: name.to_owned(),
            description: row["description"].as_str()?.to_owned(),
            color: rgb(&row["color"])?,
        },
        links,
    )
    .ok()
}

fn assignment(
    owner: Uuid,
    row: &Row,
    parents: &BTreeMap<Uuid, WorkParent>,
) -> Option<LabelAssignment> {
    Some(LabelAssignment::new(
        header(owner, row)?,
        work_scope(row, parents)?,
        id(row["labelId"].as_str()?)?,
    ))
}

fn work_scope(row: &Row, parents: &BTreeMap<Uuid, WorkParent>) -> Option<WorkScope> {
    let item_id = id(row["workId"].as_str()?)?;
    let parent = *parents.get(&item_id)?;
    let kind = if parent.task_id().is_some() {
        "subtask"
    } else {
        "task"
    };
    if row["workKind"] != kind || parent.project_id() != id(row["projectId"].as_str()?)? {
        return None;
    }
    Some(WorkScope { parent, item_id })
}

fn endpoint(value: &Value, kind: &Value) -> Option<DependencyId> {
    let target = id(value.as_str()?)?;
    match kind.as_str()? {
        "project" => Some(DependencyId::Project(target)),
        "task" => Some(DependencyId::Task(target)),
        "subtask" => Some(DependencyId::Subtask(target)),
        _ => None,
    }
}

fn attachment(
    owner: Uuid,
    row: &Row,
    parents: &BTreeMap<Uuid, WorkParent>,
) -> Option<(AttachmentScope, Attachment)> {
    let scope = match row["goalId"].as_str() {
        Some(goal) => AttachmentScope::Goal(id(goal)?),
        None => AttachmentScope::Work(work_scope(row, parents)?),
    };
    let media_type = row["mimeType"].as_str()?;
    if media_type.trim() != media_type {
        return None;
    }
    let name = row["name"].as_str()?;
    Attachment::validate_upload_name(name).ok()?;
    let fields = AttachmentFields {
        file_name: name.to_owned(),
        media_type: media_type.to_owned(),
        byte_size: row["size"].as_u64()?,
    };
    Some((
        scope,
        Attachment::restore(header(owner, row)?, scope.target(), fields).ok()?,
    ))
}

fn number(value: &Value) -> Option<i64> {
    let raw = value.as_str()?;
    let n = raw.parse::<i64>().ok()?;
    (n.to_string() == raw).then_some(n)
}

fn header(owner: Uuid, row: &Row) -> Option<Record> {
    Record::restore(
        owner,
        id(row["id"].as_str()?)?,
        row["createdAt"].as_str()?.parse().ok()?,
        row["updatedAt"].as_str()?.parse().ok()?,
        number(&row["revision"])?,
        row.get("deletedAt").and_then(|t| t.as_str()?.parse().ok()),
    )
    .ok()
}

fn title(row: &Row) -> Option<&str> {
    let raw = row["title"].as_str()?;
    (raw.trim() == raw).then_some(raw)
}

fn order(row: &Row) -> Option<u32> {
    row["sortOrder"].as_u64()?.try_into().ok()
}

fn rgb(value: &Value) -> Option<[u8; 3]> {
    let [0, r, g, b] = u32::try_from(value.as_u64()?).ok()?.to_be_bytes() else {
        return None;
    };
    Some([r, g, b])
}

fn presentation(row: &Row, description: &str) -> Option<Presentation> {
    let color = if row["color"].is_null() {
        None
    } else {
        Some(rgb(&row["color"])?)
    };
    Some(Presentation {
        description: row[description].as_str()?.to_owned(),
        icon: row["icon"].as_str()?.to_owned(),
        color,
    })
}

fn schedule(row: &Row, end: &str) -> Option<Schedule> {
    let date = |key: &str| row[key].as_str().map(str::parse::<Date>).transpose().ok();
    Schedule::new(date("startDate")?, date(end)?).ok()
}

fn project(owner: Uuid, row: &Row) -> Option<ProjectHeader> {
    let status = match row["status"].as_str()? {
        "open" => ProjectStatus::Open,
        "in_progress" => ProjectStatus::InProgress,
        "completed" => ProjectStatus::Completed,
        _ => return None,
    };
    let goal = row["goalId"]
        .as_str()
        .map(str::parse::<Uuid>)
        .transpose()
        .ok()?;
    let fields = ProjectFields {
        title: title(row)?.to_owned(),
        presentation: presentation(row, "shortDescription")?,
        readme: row["readme"].as_str()?.to_owned(),
        schedule: schedule(row, "endDate")?,
        archived: row["archived"].as_bool()?,
    };
    ProjectHeader::restore(header(owner, row)?, goal, fields, status).ok()
}

fn work(owner: Uuid, row: &Row) -> Option<(WorkParent, WorkHeader)> {
    let project_id = id(row["projectId"].as_str()?)?;
    let parent = match row["parentId"].as_str() {
        Some(task) => WorkParent::Task {
            project_id,
            task_id: id(task)?,
        },
        None => WorkParent::Project(project_id),
    };
    let status = match row["status"].as_str()? {
        "todo" => TaskStatus::Todo,
        "in_progress" => TaskStatus::InProgress,
        "done" => TaskStatus::Done,
        _ => return None,
    };
    let priority = match row["priority"].as_str()? {
        "low" => Priority::Low,
        "medium" => Priority::Medium,
        "high" => Priority::High,
        "urgent" => Priority::Urgent,
        _ => return None,
    };
    let details = TaskDetails {
        description: row["description"].as_str()?.to_owned(),
        priority,
        schedule: schedule(row, "dueDate")?,
        estimate: row["estimatePoints"]
            .as_f64()
            .map(Estimate::new)
            .transpose()
            .ok()?,
        tracked_minutes: row["trackedMinutes"]
            .as_u64()
            .map(u32::try_from)
            .transpose()
            .ok()?,
    };
    let fields = WorkFields {
        title: title(row)?.to_owned(),
        details,
        order: order(row)?,
    };
    Some((
        parent,
        WorkHeader::restore(header(owner, row)?, fields, status).ok()?,
    ))
}

fn view(owner: Uuid, row: &Row) -> Option<ProjectView> {
    let layout = match row["layout"].as_str()? {
        "table" => ViewLayout::Table,
        "board" => ViewLayout::Board,
        "roadmap" => ViewLayout::Roadmap,
        _ => return None,
    };
    let filter = row["taskFilter"].as_str()?;
    if filter.trim() != filter || filter.contains('\0') {
        return None;
    }
    let source = |key: &str| match row[key].as_str() {
        Some(value) => Some(Some(id(value)?)),
        None => Some(None),
    };
    let column = source("boardColumnFieldId")?;
    let swimlane = parse_swimlane(row)?;
    let group = parse_table_grouping(row)?;
    let widths = parse_column_widths(row, layout)?;
    let columns = parse_table_columns(row, layout)?;
    let start = source("roadmapStartFieldId")?;
    let end = source("roadmapEndFieldId")?;
    ProjectView::restore(
        header(owner, row)?,
        id(row["projectId"].as_str()?)?,
        title(row)?,
        layout,
        filter,
        sort(row)?,
        order(row)?,
    )
    .and_then(|view| view.restore_board_column(column))
    .and_then(|view| view.restore_board_swimlane(swimlane))
    .and_then(|view| view.restore_table_grouping(group))
    .and_then(|view| view.restore_table_column_widths(widths))
    .and_then(|view| view.restore_table_columns(columns))
    .and_then(|view| view.restore_roadmap_dates(start, end))
    .ok()
}

fn sort(row: &Row) -> Option<ViewSort> {
    let mut levels = Vec::new();
    for (index, (field, direction)) in [
        ("sortField", "sortDirection"),
        ("thenField", "thenDirection"),
    ]
    .into_iter()
    .enumerate()
    {
        if row[field].is_null() && row[direction].is_null() {
            continue;
        }
        if index != levels.len() {
            return None;
        }
        let field = match row[field].as_str()? {
            "title" => TaskSortField::Title,
            "status" => TaskSortField::Status,
            "priority" => TaskSortField::Priority,
            "start" => TaskSortField::Start,
            "due" => TaskSortField::Due,
            _ => return None,
        };
        let direction = match row[direction].as_str()? {
            "asc" => SortDirection::Asc,
            "desc" => SortDirection::Desc,
            _ => return None,
        };
        levels.push(TaskSort { field, direction });
    }
    ViewSort::new(levels).ok()
}

fn tombstone(owner: Uuid, row: &Row) -> Option<BackupTombstone> {
    let record = header(owner, row)?;
    Some(match row["kind"].as_str()? {
        "goal" => BackupTombstone::Goal(record),
        "project" => BackupTombstone::Project(record),
        "task" => {
            BackupTombstone::Work(WorkParent::Project(id(row["projectId"].as_str()?)?), record)
        }
        "subtask" => BackupTombstone::Work(
            WorkParent::Task {
                project_id: id(row["projectId"].as_str()?)?,
                task_id: id(row["parentId"].as_str()?)?,
            },
            record,
        ),
        _ => return None,
    })
}

fn event(row: &Row) -> Option<BackupEvent> {
    let kind = ["goal", "project", "task", "subtask"]
        .into_iter()
        .find(|&k| row["kind"] == k)?;
    let (_, keys) = COLLECTIONS.iter().find(|(name, _)| *name == "activity")?;
    let changes = keys
        .iter()
        .copied()
        .filter(|key| row[*key] == true)
        .collect();
    let source = match row.get("source") {
        Some(value) if value == "taskies" => Some(ActivitySource::Taskies),
        None => None,
        Some(_) => return None,
    };
    Some(BackupEvent {
        source,
        id: id(row["recordId"].as_str()?)?,
        kind,
        revision: number(&row["revision"])?,
        at: row["occurredAt"].as_str()?.parse().ok()?,
        changes,
    })
}
