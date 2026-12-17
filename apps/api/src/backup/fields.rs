//! Only relationships inside the uploaded account are consulted. IDs never
//! resolve against projects or options already present on the receiving server.

use std::collections::{BTreeMap, HashMap, HashSet};

use milestones_core::{FieldType, FieldValue, Iteration, TaskFilter};
use serde_json::Value;
use uuid::Uuid;

use crate::backup::data::id;

type Row = BTreeMap<String, Value>;

#[derive(Default)]
pub(super) struct FieldIndex {
    projects: HashSet<Uuid>,
    fields: HashMap<Uuid, (Uuid, FieldType)>,
    tasks: HashMap<Uuid, Uuid>,
    subtasks: HashSet<(Uuid, Uuid)>,
    values: HashSet<(Uuid, Uuid)>,
    options: HashMap<Uuid, Uuid>,
    iterations: HashMap<Uuid, Uuid>,
    calendar: Option<Calendar>,
    last_group: Option<(Uuid, Uuid)>,
    names: HashSet<String>,
}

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

impl FieldIndex {
    pub(super) fn record(&mut self, collection: &str, row: &Row) -> Option<()> {
        match collection {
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
                self.fields.insert(field, (project, field_type));
            }
            "views" => self.view(row)?,
            "tasks" => self.task(row)?,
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

    fn view(&self, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        let layout = row["layout"].as_str()?;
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
        self.view_filter(row)
    }

    fn view_filter(&self, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        let at = row["updatedAt"].as_str()?.parse().ok()?;
        let filter = TaskFilter::parse_at(row["taskFilter"].as_str()?, at).ok()?;
        filter
            .number_fields()
            .iter()
            .all(|field| self.fields.get(field) == Some(&(project, FieldType::Number)))
            .then_some(())
    }

    fn task(&mut self, row: &Row) -> Option<()> {
        let project = id(row["projectId"].as_str()?)?;
        if !self.projects.contains(&project) {
            return None;
        }
        if let Some(parent) = row["parentId"].as_str() {
            self.subtasks.insert((id(parent)?, project));
        } else {
            self.tasks.insert(id(row["id"].as_str()?)?, project);
        }
        Some(())
    }

    pub(super) fn has_project(&self, id: Uuid) -> bool {
        self.projects.contains(&id)
    }

    pub(super) fn has_task(&self, id: Uuid, project: Uuid) -> bool {
        self.tasks.get(&id) == Some(&project)
    }

    pub(super) fn valid_subtask_parents(&self) -> bool {
        self.subtasks
            .iter()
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
        self.options.insert(id(row["id"].as_str()?)?, field);
        Some(())
    }

    fn iteration(&mut self, row: &Row, project: Uuid, field: Uuid) -> Option<()> {
        let group = (project, field);
        let item = parse_iteration(row)?;
        let previous = match &self.calendar {
            Some(previous) if group < previous.group => return None,
            Some(previous) if group == previous.group => Some(&previous.item),
            _ => None,
        };
        if !item.follows(previous) {
            return None;
        }
        self.iterations.insert(item.id, field);
        self.calendar = Some(Calendar { group, item });
        Some(())
    }

    fn value(&mut self, row: &Row, project: Uuid, field: Uuid, expected: FieldType) -> Option<()> {
        let task = id(row["taskId"].as_str()?)?;
        if self.tasks.get(&task) != Some(&project) || !self.values.insert((task, field)) {
            return None;
        }
        match parse_value(row, expected)? {
            FieldValue::SingleSelect(id) => (self.options.get(&id) == Some(&field)).then_some(()),
            FieldValue::Iteration(id) => (self.iterations.get(&id) == Some(&field)).then_some(()),
            _ => Some(()),
        }
    }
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
