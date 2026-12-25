//! Only relationships inside the uploaded account are consulted. IDs never
//! resolve against projects or options already present on the receiving server.

use std::collections::{BTreeMap, HashMap, HashSet};

use milestones_core::{
    AppLink, AppLinks, BoardSwimlane, FieldType, FieldValue, Iteration, IterationSchedule,
    MAX_WIP_COLUMNS, MAX_WIP_ITEMS, TableGrouping, TaskFilter, ViewLayout, WipLane, WipLimit,
};
use serde_json::Value;
use uuid::Uuid;

use crate::data::id;

type Row = BTreeMap<String, Value>;

#[derive(Default)]
pub(super) struct FieldIndex {
    goals: HashSet<Uuid>,
    projects: HashSet<Uuid>,
    fields: HashMap<Uuid, (Uuid, FieldType)>,
    tasks: HashMap<Uuid, Uuid>,
    subtasks: HashMap<Uuid, (Uuid, Uuid)>,
    links: Option<(Uuid, AppLinks)>,
    values: HashSet<(Uuid, Uuid)>,
    options: HashSet<(Uuid, Uuid)>,
    iterations: HashSet<(Uuid, Uuid)>,
    display_views: HashMap<Uuid, Uuid>,
    visible: HashMap<Uuid, HashSet<Uuid>>,
    boards: HashMap<Uuid, (Uuid, Option<Uuid>)>,
    limits: HashMap<Uuid, LaneKeys>,
    missing_calendar: HashSet<Uuid>,
    calendar: Option<Calendar>,
    last_group: Option<(Uuid, Uuid)>,
    names: HashSet<String>,
}

type LaneKeys = HashSet<(&'static str, Uuid)>;

struct Calendar {
    group: (Uuid, Uuid),
    item: Iteration,
}

pub(super) fn kind(row: &Row) -> Option<FieldType> {
    match row["fieldType"].as_str()? {
        "number" => Some(FieldType::Number),
        "text" => Some(FieldType::Text),
        "date" => Some(FieldType::Date),
        "single_select" => Some(FieldType::SingleSelect),
        "iteration" => Some(FieldType::Iteration),
        _ => None,
    }
}

pub(super) fn parse_table_grouping(row: &Row) -> Option<TableGrouping> {
    let value = match row.get("tableGrouping") {
        None => TableGrouping::None,
        Some(value) => TableGrouping::parse(value.as_str()?)?,
    };
    (value == TableGrouping::None || row["layout"] == "table").then_some(value)
}

pub(super) fn parse_column_widths(row: &Row, layout: ViewLayout) -> Option<BTreeMap<String, u16>> {
    let widths = match row.get("tableColumnWidths") {
        None => BTreeMap::new(),
        Some(value) => value
            .as_object()?
            .iter()
            .map(|(key, value)| Some((key.clone(), u16::try_from(value.as_u64()?).ok()?)))
            .collect::<Option<_>>()?,
    };
    layout.validate_table_column_widths(&widths).ok()?;
    Some(widths)
}

pub(super) fn parse_table_columns(row: &Row, layout: ViewLayout) -> Option<Vec<String>> {
    let columns = match row.get("tableColumns") {
        None => Vec::new(),
        Some(value) => value
            .as_array()?
            .iter()
            .map(|column| column.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
    };
    layout.validate_table_columns(&columns).ok()?;
    Some(columns)
}

pub(super) fn parse_swimlane(row: &Row) -> Option<BoardSwimlane> {
    match row["boardSwimlane"].as_str()? {
        "none" => Some(BoardSwimlane::None),
        "priority" if row["layout"] == "board" => Some(BoardSwimlane::Priority),
        "assignee" if row["layout"] == "board" => Some(BoardSwimlane::Assignee),
        _ => None,
    }
}

pub(super) fn parse_schedule(row: &Row) -> Option<Option<IterationSchedule>> {
    let duration = &row["autoDurationDays"];
    let rest = &row["autoBreakDays"];
    if duration.is_null() && rest.is_null() {
        return Some(None);
    }
    if kind(row)? != FieldType::Iteration {
        return None;
    }
    let schedule = IterationSchedule::new(
        duration.as_i64()?.try_into().ok()?,
        rest.as_i64()?.try_into().ok()?,
    )
    .ok()?;
    Some(Some(schedule))
}

impl FieldIndex {
    pub(super) fn record(&mut self, collection: &str, row: &Row) -> Option<()> {
        match collection {
            "goals" => {
                self.goals.insert(id(row["id"].as_str()?)?);
            }
            "attachments" if !row["goalId"].is_null() => {
                self.goals
                    .contains(&id(row["goalId"].as_str()?)?)
                    .then_some(())?;
            }
            "projects" => {
                self.projects.insert(id(row["id"].as_str()?)?);
            }
            "fields" => {
                let project = id(row["projectId"].as_str()?)?;
                let field = id(row["id"].as_str()?)?;
                let field_type = kind(row)?;
                if !self.projects.contains(&project)
                    || (field_type != FieldType::Number && !row["unit"].is_null())
                {
                    return None;
                }
                if parse_schedule(row)?.is_some() {
                    self.missing_calendar.insert(field);
                }
                self.fields.insert(field, (project, field_type));
            }
            "views" => self.view(row)?,
            "viewVisibleFields" => {
                let project = id(row["projectId"].as_str()?)?;
                let view = id(row["viewId"].as_str()?)?;
                let field = id(row["fieldId"].as_str()?)?;
                let selected = self.visible.entry(view).or_default();
                if self.display_views.get(&view) != Some(&project)
                    || self.fields.get(&field)?.0 != project
                    || selected.len() >= 100
                    || !selected.insert(field)
                {
                    return None;
                }
            }
            "viewWipLimits" => self.wip(row)?,
            "tasks" => self.task(row)?,
            "workLinks" => self.link(row)?,
            "fieldOptions" | "fieldIterations" | "fieldValues" => {
                let project = id(row["projectId"].as_str()?)?;
                let field = id(row["fieldId"].as_str()?)?;
                let field_type = kind(row)?;
                if self.fields.get(&field) != Some(&(project, field_type)) {
                    return None;
                }
                match collection {
                    "fieldOptions" if field_type == FieldType::SingleSelect => {
                        self.option(row, project, field)?
                    }
                    "fieldIterations" if field_type == FieldType::Iteration => {
                        self.iteration(row, project, field)?
                    }
                    "fieldValues" => self.value(row, project, field, field_type)?,
                    _ => return None,
                }
            }
            _ => {}
        }
        Some(())
    }

    fn view(&mut self, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        let layout = row["layout"].as_str()?;
        parse_swimlane(row)?;
        parse_table_grouping(row)?;
        let view_layout = match layout {
            "table" => ViewLayout::Table,
            "board" => ViewLayout::Board,
            "roadmap" => ViewLayout::Roadmap,
            _ => return None,
        };
        parse_column_widths(row, view_layout)?;
        parse_table_columns(row, view_layout)?;
        for (key, required_layout, kinds) in [
            (
                "boardColumnFieldId",
                "board",
                &[FieldType::SingleSelect, FieldType::Iteration][..],
            ),
            ("roadmapStartFieldId", "roadmap", &[FieldType::Date][..]),
            ("roadmapEndFieldId", "roadmap", &[FieldType::Date][..]),
        ] {
            if !row[key].is_null() {
                let field = id(row[key].as_str()?)?;
                let &(owner_project, kind) = self.fields.get(&field)?;
                if layout != required_layout || project != owner_project || !kinds.contains(&kind) {
                    return None;
                }
            }
        }
        if matches!(layout, "table" | "board") {
            self.display_views.insert(id(row["id"].as_str()?)?, project);
        }
        if layout == "board" {
            let selected = match row["boardColumnFieldId"].as_str() {
                Some(field) => Some(id(field)?),
                None => None,
            };
            self.boards
                .insert(id(row["id"].as_str()?)?, (project, selected));
        }
        self.view_filter(row)
    }

    fn view_filter(&self, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        let at = row["updatedAt"].as_str()?.parse().ok()?;
        let filter = TaskFilter::parse_at(row["taskFilter"].as_str()?, at).ok()?;
        filter
            .field_references()
            .all(|(field, kind)| self.fields.get(&field) == Some(&(project, kind)))
            .then_some(())
    }

    fn wip(&mut self, row: &Row) -> Option<()> {
        let view = id(row["viewId"].as_str()?)?;
        let &(project, selected) = self.boards.get(&view)?;
        let lane = parse_wip(row)?.lane;
        if id(row["projectId"].as_str()?)? != project || !lane.supports(selected.is_some()) {
            return None;
        }
        let valid_lane = match lane {
            WipLane::SingleSelect(option) => self.options.contains(&(selected?, option)),
            WipLane::Iteration(cycle) => self.iterations.contains(&(selected?, cycle)),
            _ => true,
        };
        let limits = self.limits.entry(view).or_default();
        (valid_lane && limits.len() < MAX_WIP_COLUMNS && limits.insert(lane.key())).then_some(())
    }

    fn task(&mut self, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        if !self.projects.contains(&project) {
            return None;
        }
        if let Some(parent) = row["parentId"].as_str() {
            self.subtasks
                .insert(id(row["id"].as_str()?)?, (id(parent)?, project));
        } else {
            self.tasks.insert(id(row["id"].as_str()?)?, project);
        }
        Some(())
    }

    fn link(&mut self, row: &Row) -> Option<()> {
        let work = id(row["workId"].as_str()?)?;
        let project = id(row["projectId"].as_str()?)?;
        match row["workKind"].as_str()? {
            "task" if self.has_task(work, project) => {}
            "subtask" if self.subtasks.get(&work)?.1 == project => {}
            _ => return None,
        }
        // A sorted stream needs at most one work item's links in memory.
        if self.links.as_ref().is_some_and(|(last, _)| *last > work) {
            return None;
        }
        if self.links.as_ref().is_none_or(|(last, _)| *last != work) {
            self.links = Some((work, AppLinks::default()));
        }
        append_link(&mut self.links.as_mut()?.1, row)
    }

    pub(super) fn has_project(&self, id: Uuid) -> bool {
        self.projects.contains(&id)
    }

    pub(super) fn has_task(&self, id: Uuid, project: Uuid) -> bool {
        self.tasks.get(&id) == Some(&project)
    }

    pub(super) fn complete(&self) -> bool {
        self.missing_calendar.is_empty()
            && self
                .subtasks
                .values()
                .all(|(parent, project)| self.tasks.get(parent) == Some(project))
    }

    fn option(&mut self, row: &Row, project: Uuid, field: Uuid) -> Option<()> {
        let group = (project, field);
        if self.last_group != Some(group) {
            if self.last_group.is_some_and(|last| last > group) {
                return None;
            }
            self.last_group = Some(group);
            self.names.clear();
        }
        let name = row["name"].as_str()?;
        if self.names.len() >= 32
            || row["sortOrder"].as_u64()? != self.names.len() as u64
            || row["color"].as_u64()? > 0xffffff
            || row["description"].as_str()?.chars().count() > 256
            || name.trim() != name
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
            || !self.names.insert(name.to_lowercase())
        {
            return None;
        }
        self.options
            .insert((field, id(row["id"].as_str()?)?))
            .then_some(())
    }

    fn iteration(&mut self, row: &Row, project: Uuid, field: Uuid) -> Option<()> {
        let group = (project, field);
        let item = parse_iteration(row)?;
        let previous = match &self.calendar {
            Some(previous) if group < previous.group => return None,
            Some(previous) if group == previous.group => Some(&previous.item),
            _ => None,
        };
        if !item.follows(previous) || !self.iterations.insert((field, item.id)) {
            return None;
        }
        self.missing_calendar.remove(&field);
        self.calendar = Some(Calendar { group, item });
        Some(())
    }

    fn value(&mut self, row: &Row, project: Uuid, field: Uuid, expected: FieldType) -> Option<()> {
        let task = id(row["taskId"].as_str()?)?;
        if self.tasks.get(&task) != Some(&project) || !self.values.insert((task, field)) {
            return None;
        }
        match parse_value(row, expected)? {
            FieldValue::SingleSelect(id) => self.options.contains(&(field, id)).then_some(()),
            FieldValue::Iteration(id) => self.iterations.contains(&(field, id)).then_some(()),
            _ => Some(()),
        }
    }
}

pub(super) fn parse_label_links(value: &Value) -> Option<AppLinks> {
    let rows = value.as_array()?;
    if rows.len() > 32 {
        return None;
    }
    let mut links = AppLinks::default();
    for row in rows {
        let [app, server, id] = row.as_array()?.as_slice() else {
            return None;
        };
        links
            .insert(
                AppLink::new(
                    app.as_str()?.parse().ok()?,
                    server.as_str()?.to_owned(),
                    id.as_str()?.to_owned(),
                )
                .ok()?,
            )
            .ok()?;
    }
    milestones_core::validate_label_links(&links).ok()?;
    Some(links)
}

pub(super) fn append_link(links: &mut AppLinks, row: &Row) -> Option<()> {
    if row["position"].as_u64()? != links.as_slice().len() as u64 {
        return None;
    }
    let link = AppLink::new(
        row["app"].as_str()?.parse().ok()?,
        row["server"].as_str()?.to_owned(),
        row["remoteId"].as_str()?.to_owned(),
    )
    .ok()?;
    links.insert(link).ok()
}

pub(super) fn parse_wip(row: &Row) -> Option<WipLimit> {
    let lane_id = match row["laneId"].as_str() {
        Some(value) => id(value)?,
        None => Uuid::nil(),
    };
    let max_items = u32::try_from(row["maxItems"].as_u64()?).ok()?;
    (max_items <= MAX_WIP_ITEMS).then_some(WipLimit {
        lane: WipLane::from_key(row["laneKind"].as_str()?, lane_id)?,
        max_items,
    })
}

pub(super) fn parse_iteration(row: &Row) -> Option<Iteration> {
    Some(Iteration {
        id: id(row["id"].as_str()?)?,
        ordinal: row["ordinal"].as_i64()?.try_into().ok()?,
        first_date: row["firstDate"].as_str()?.parse().ok()?,
        last_date: row["lastDate"].as_str()?.parse().ok()?,
        duration_days: row["durationDays"].as_i64()?.try_into().ok()?,
        name: row["name"].as_str().map(str::to_owned),
    })
}

pub(super) fn parse_value(row: &Row, expected: FieldType) -> Option<FieldValue> {
    let populated = [
        "textValue",
        "dateValue",
        "numberValue",
        "optionId",
        "iterationId",
    ]
    .into_iter()
    .filter(|key| !row[*key].is_null())
    .count();
    if populated != 1 {
        return None;
    }
    let value = match expected {
        FieldType::Text => FieldValue::Text(row["textValue"].as_str()?.to_owned()),
        FieldType::Number => FieldValue::Number(row["numberValue"].as_f64()?),
        FieldType::Date => FieldValue::Date(row["dateValue"].as_str()?.parse().ok()?),
        FieldType::Iteration => FieldValue::Iteration(id(row["iterationId"].as_str()?)?),
        FieldType::SingleSelect => FieldValue::SingleSelect(id(row["optionId"].as_str()?)?),
    };
    value.validate().ok()?;
    Some(value)
}
