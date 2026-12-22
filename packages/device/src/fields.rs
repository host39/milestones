use std::collections::{BTreeMap, HashMap, HashSet};

use async_trait::async_trait;
use milestones_core::{
    CapturedTasks, DomainError, DomainResult, Edit, FieldChange, FieldConversion, FieldImpact,
    FieldOption, FieldRepository, FieldType, FieldValue, Iteration, IterationBatch,
    IterationSchedule, MAX_CONVERSION_VALUES, NewField, OptionInput, PaginatedResult,
    PaginationOptions, ProjectField, ProjectHeader, Record, WipLane, WorkParent, WorkScope, stale,
};
use uuid::Uuid;

use crate::rows::{FieldRow, WorkRow};
use crate::store::{Data, Store, advance, changed, is_live, page};
use crate::work::with_record;

fn in_use(message: &str) -> DomainError {
    DomainError::business_rule(message, "FIELD_IN_USE")
}

impl FieldRow {
    fn new(field: ProjectField) -> Self {
        Self {
            field,
            options: Vec::new(),
            retired: Vec::new(),
            iterations: Vec::new(),
            schedule: None,
        }
    }

    fn set_record(&mut self, record: Record) -> DomainResult<()> {
        let field = &self.field;
        self.field = ProjectField::restore(
            record,
            field.project_id(),
            field.title(),
            field.field_type(),
            field.unit(),
            field.order(),
        )?;
        Ok(())
    }

    pub fn has_option(&self, id: Uuid) -> bool {
        self.options.iter().any(|option| option.id == id)
    }

    pub fn iteration(&self, id: Uuid) -> Option<&Iteration> {
        self.iterations.iter().find(|item| item.id == id)
    }
}

impl Data {
    pub fn live_field(&self, owner: Uuid, project: Uuid, id: Uuid) -> Option<&FieldRow> {
        self.live_project(owner, project)?;
        self.fields
            .get(id)
            .filter(|row| is_live(row.record(), owner) && row.field.project_id() == project)
    }

    pub fn require_field(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<&FieldRow> {
        self.live_field(owner, project, id)
            .ok_or_else(|| DomainError::not_found("Field", id.to_string()))
    }

    fn field_mut(&mut self, id: Uuid) -> DomainResult<&mut FieldRow> {
        self.fields.edit(id).ok_or_else(stale)
    }

    /// Live fields in the order the project shows them.
    pub fn fields_of(&self, project: Uuid) -> Vec<&FieldRow> {
        let mut rows: Vec<&FieldRow> = self
            .fields
            .values()
            .filter(|row| row.field.project_id() == project && !row.record().is_deleted())
            .collect();
        rows.sort_by_key(|row| (row.field.order(), row.field.id()));
        rows
    }

    /// The project's record when its fields can be edited.
    fn field_parent(&self, owner: Uuid, project: Uuid) -> DomainResult<Record> {
        let row = self.require_project(owner, project)?;
        ProjectField::require_edit(*row.record(), owner, row.header.fields().archived)?;
        Ok(*row.record())
    }

    /// A project's next revision when its views or fields change.
    pub fn touch_project(
        &mut self,
        project: Uuid,
        edit: Edit,
        changed: &'static str,
    ) -> DomainResult<()> {
        let row = self.projects.edit(project).ok_or_else(stale)?;
        let header = &row.header;
        let record = advance(header.record(), edit.at)?;
        row.header = ProjectHeader::restore(
            record,
            header.goal_id(),
            header.fields().clone(),
            header.status(),
        )?;
        self.log(&record, edit.actor, &[changed]);
        Ok(())
    }

    /// Every task with a value for the field, deleted ones included, in ID order.
    fn holders(&self, field: Uuid) -> impl Iterator<Item = (&WorkRow, &FieldValue)> {
        self.work
            .values()
            .filter_map(move |row| row.values.get(&field).map(|value| (row, value)))
    }

    /// Checks a new value and stores it. Reports whether it differs.
    pub fn write_value(
        &mut self,
        project: Uuid,
        field: Uuid,
        edit: Edit,
        value: Option<&FieldValue>,
    ) -> DomainResult<bool> {
        let (definition, task) = self.field_target(edit.owner, project, edit.id, field)?;
        let record = *task.record();
        let current = task.values.get(&field);
        let next = definition
            .field
            .field_type()
            .edit_value(record, edit, current, value)?;
        if next.revision() == record.revision() {
            return Ok(false);
        }
        match value {
            Some(FieldValue::SingleSelect(id)) if !definition.has_option(*id) => {
                return Err(DomainError::not_found("Field option", id.to_string()));
            }
            Some(FieldValue::Iteration(id)) if definition.iteration(*id).is_none() => {
                return Err(DomainError::not_found("Iteration", id.to_string()));
            }
            _ => {}
        }
        let row = self.work.edit(edit.id).ok_or_else(stale)?;
        match value {
            Some(value) => row.values.insert(field, value.clone()),
            None => row.values.remove(&field),
        };
        Ok(true)
    }

    fn field_target(
        &self,
        owner: Uuid,
        project: Uuid,
        task: Uuid,
        field: Uuid,
    ) -> DomainResult<(&FieldRow, &WorkRow)> {
        let scope = WorkScope {
            parent: WorkParent::Project(project),
            item_id: task,
        };
        self.live_field(owner, project, field)
            .zip(self.live_work(owner, scope))
            .ok_or_else(|| DomainError::not_found("Task field", field.to_string()))
    }

    /// Ends one edit of a task's values and dates, however many of them changed.
    pub fn finish_values(
        &mut self,
        edit: Edit,
        start: bool,
        end: bool,
        custom: bool,
    ) -> DomainResult<i64> {
        if !start && !end && !custom {
            return Ok(edit.expected_revision);
        }
        let row = self.work.edit(edit.id).ok_or_else(stale)?;
        let record = advance(row.item.record(), edit.at)?;
        row.item = with_record(&row.item, record)?;
        let fields = changed([(start, "start"), (end, "end"), (custom, "customFields")]);
        self.log(&record, edit.actor, &fields);
        Ok(record.revision())
    }

    fn check_field_use(&self, project: Uuid, edit: Edit, kind: FieldType) -> DomainResult<()> {
        let views: Vec<_> = self
            .views
            .values()
            .map(|row| &row.view)
            .filter(|view| view.project_id() == project && !view.record().is_deleted())
            .collect();
        for view in &views {
            if view
                .parsed_filter()?
                .field_references()
                .any(|reference| reference == (edit.id, kind))
            {
                return Err(in_use(match kind {
                    FieldType::Number => {
                        "Clear this Number field from saved view filters before deleting it."
                    }
                    _ => "Clear this Date field from saved view filters before deleting it.",
                }));
            }
        }
        if views.iter().any(|view| {
            view.visible_field_ids().contains(&edit.id)
                || [
                    view.board_column_field_id(),
                    view.roadmap_start_field_id(),
                    view.roadmap_end_field_id(),
                ]
                .contains(&Some(edit.id))
        }) {
            return Err(in_use(
                "Clear this field from view settings before deleting it.",
            ));
        }
        Ok(())
    }

    fn check_option_limits(
        &self,
        project: Uuid,
        field: Uuid,
        removed: &[FieldOption],
    ) -> DomainResult<()> {
        let limited = self.views.values().any(|row| {
            row.view.project_id() == project
                && !row.record().is_deleted()
                && row.view.board_column_field_id() == Some(field)
                && row.limits.iter().any(|limit| {
                    matches!(limit.lane, WipLane::SingleSelect(id)
                        if removed.iter().any(|option| option.id == id))
                })
        });
        if limited {
            return Err(in_use(
                "Clear the column's WIP limit before removing the option.",
            ));
        }
        Ok(())
    }

    pub fn append_iterations(
        &mut self,
        project: Uuid,
        edit: Edit,
        batch: IterationBatch,
    ) -> DomainResult<(i64, Vec<Iteration>)> {
        self.field_parent(edit.owner, project)?;
        let row = self.require_field(edit.owner, project, edit.id)?;
        let (record, items) = row
            .field
            .append_iterations(edit, row.iterations.last(), batch)?;
        let row = self.field_mut(edit.id)?;
        row.set_record(record)?;
        row.iterations.extend(items.iter().cloned());
        Ok((record.revision(), items))
    }

    fn convert_values(&mut self, edit: Edit, plan: FieldConversion) -> DomainResult<()> {
        let mut options: BTreeMap<i32, FieldOption> = BTreeMap::new();
        let mut retired = Vec::new();
        for (order, option) in plan.options {
            match order {
                Some(order) => {
                    options.insert(order, option);
                }
                None => retired.push(option),
            }
        }
        let row = self.field_mut(edit.id)?;
        row.options = options.into_values().collect();
        row.retired = retired;
        for (task, option) in plan.assignments {
            let row = self.work.edit(task).ok_or_else(stale)?;
            row.values.insert(edit.id, FieldValue::SingleSelect(option));
            if row.is_live() {
                let record = advance(row.item.record(), edit.at)?;
                row.item = with_record(&row.item, record)?;
                self.log(&record, edit.actor, &["customFields"]);
            }
        }
        Ok(())
    }
}

#[async_trait]
impl FieldRepository for Store {
    async fn impact(&self, owner: Uuid, project: Uuid, field: Uuid) -> DomainResult<FieldImpact> {
        self.read(|data| {
            let row = data.require_field(owner, project, field)?;
            let stored = data.holders(field).count() as u64;
            let live: Vec<(Uuid, i64)> = data
                .holders(field)
                .filter(|(task, _)| task.is_live())
                .map(|(task, _)| (task.id(), task.record().revision()))
                .collect();
            Ok(FieldImpact {
                revision: row.record().revision(),
                task_count: live.len() as u64,
                conversion_tasks: row.field.can_capture(stored).then_some(live),
            })
        })
    }

    async fn convert_text(
        &self,
        project: Uuid,
        edit: Edit,
        tasks: CapturedTasks,
    ) -> DomainResult<ProjectField> {
        self.write(|data| {
            let parent = data.field_parent(edit.owner, project)?;
            let mut field = data
                .require_field(edit.owner, project, edit.id)?
                .field
                .clone();
            let rows = data
                .holders(edit.id)
                .take(MAX_CONVERSION_VALUES + 1)
                .map(|(task, value)| {
                    let text = match value {
                        FieldValue::Text(text) => Some(text.clone()),
                        _ => None,
                    };
                    (*task.record(), text)
                })
                .collect();
            if let Some(plan) = tasks.prepare(&mut field, parent, edit, rows)? {
                data.field_mut(edit.id)?.field = field.clone();
                data.convert_values(edit, plan)?;
                data.touch_project(project, edit, "fields")?;
            }
            Ok(field)
        })
    }

    async fn iteration_schedule(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Option<IterationSchedule>)> {
        self.read(|data| {
            let row = data.require_field(owner, project, field)?;
            row.field.require_iterations()?;
            Ok((row.record().revision(), row.schedule))
        })
    }

    async fn set_iteration_schedule(
        &self,
        project: Uuid,
        edit: Edit,
        schedule: Option<IterationSchedule>,
    ) -> DomainResult<i64> {
        self.write(|data| {
            data.field_parent(edit.owner, project)?;
            let row = data.require_field(edit.owner, project, edit.id)?;
            let current = row.schedule;
            let record =
                row.field
                    .schedule_revision(edit, current, schedule, row.iterations.last())?;
            if current != schedule {
                let row = data.field_mut(edit.id)?;
                row.set_record(record)?;
                row.schedule = schedule;
            }
            Ok(record.revision())
        })
    }

    async fn iterations(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<Iteration>)> {
        self.read(|data| {
            let row = data.require_field(owner, project, field)?;
            row.field.require_iterations()?;
            let items = row.iterations.iter().collect();
            Ok((
                row.record().revision(),
                page(items, options, Iteration::clone),
            ))
        })
    }

    async fn append_iterations(
        &self,
        project: Uuid,
        edit: Edit,
        batch: IterationBatch,
    ) -> DomainResult<(i64, Vec<Iteration>)> {
        self.write(|data| data.append_iterations(project, edit, batch))
    }

    async fn update_iteration(
        &self,
        project: Uuid,
        edit: Edit,
        iteration: Uuid,
        name: Option<&str>,
        duration_days: i32,
    ) -> DomainResult<(i64, Iteration)> {
        self.write(|data| {
            let parent = data.field_parent(edit.owner, project)?;
            let row = data.require_field(edit.owner, project, edit.id)?;
            row.field.require_iterations()?;
            let index = row
                .iterations
                .iter()
                .position(|item| item.id == iteration)
                .ok_or_else(|| DomainError::not_found("Iteration", iteration.to_string()))?;
            let next_start = row.iterations.get(index + 1).map(|item| item.first_date);
            let mut item = row.iterations[index].clone();
            let record = row.field.update_iteration(
                parent,
                edit,
                &mut item,
                name,
                duration_days,
                next_start,
            )?;
            if record.revision() != edit.expected_revision {
                let row = data.field_mut(edit.id)?;
                row.set_record(record)?;
                row.iterations[index] = item.clone();
                data.touch_project(project, edit, "fields")?;
            }
            Ok((record.revision(), item))
        })
    }

    async fn options(
        &self,
        owner: Uuid,
        project: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Vec<FieldOption>)> {
        self.read(|data| {
            let row = data.require_field(owner, project, field)?;
            row.field.require_options()?;
            Ok((row.record().revision(), row.options.clone()))
        })
    }

    async fn replace_options(
        &self,
        project: Uuid,
        edit: Edit,
        input: Vec<OptionInput>,
    ) -> DomainResult<(i64, Vec<FieldOption>)> {
        self.write(|data| {
            data.field_parent(edit.owner, project)?;
            let row = data.require_field(edit.owner, project, edit.id)?;
            row.field.require_options()?;
            // Whether a live task still refers to the option.
            let mut stored: HashMap<Uuid, bool> = HashMap::new();
            for (task, value) in data.holders(edit.id) {
                if let FieldValue::SingleSelect(id) = value {
                    *stored.entry(*id).or_default() |= task.is_live();
                }
            }
            let used: HashSet<Uuid> = stored
                .iter()
                .filter_map(|(id, live)| live.then_some(*id))
                .collect();
            let (record, options) = row
                .field
                .replace_options(edit, &row.options, &used, input)?;
            if record.revision() != edit.expected_revision {
                let removed: Vec<FieldOption> = row
                    .options
                    .iter()
                    .filter(|option| options.iter().all(|next| next.id != option.id))
                    .cloned()
                    .collect();
                data.check_option_limits(project, edit.id, &removed)?;
                let row = data.field_mut(edit.id)?;
                row.set_record(record)?;
                row.options = options.clone();
                row.retired.extend(removed);
                row.retired.retain(|option| stored.contains_key(&option.id));
            }
            Ok((record.revision(), options))
        })
    }

    async fn value(
        &self,
        owner: Uuid,
        project: Uuid,
        task: Uuid,
        field: Uuid,
    ) -> DomainResult<(i64, Option<FieldValue>)> {
        self.read(|data| {
            let (_, row) = data.field_target(owner, project, task, field)?;
            Ok((row.record().revision(), row.values.get(&field).cloned()))
        })
    }

    async fn set_value(
        &self,
        project: Uuid,
        field: Uuid,
        field_revision: i64,
        edit: Edit,
        value: Option<&FieldValue>,
    ) -> DomainResult<i64> {
        self.write(|data| {
            data.field_parent(edit.owner, project)?;
            let row = data.require_field(edit.owner, project, field)?;
            if row.record().revision() != field_revision {
                return Err(stale());
            }
            let custom = data.write_value(project, field, edit, value)?;
            data.finish_values(edit, false, false, custom)
        })
    }

    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectField>> {
        self.read(|data| {
            data.require_project(owner, project)?;
            Ok(page(data.fields_of(project), options, |row| {
                row.field.clone()
            }))
        })
    }

    async fn get(
        &self,
        owner: Uuid,
        project: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<ProjectField>> {
        Ok(self.read(|data| {
            data.live_field(owner, project, id)
                .map(|row| row.field.clone())
        }))
    }

    async fn create(&self, edit: Edit, input: NewField) -> DomainResult<ProjectField> {
        self.write(|data| {
            let parent = data.field_parent(edit.owner, edit.id)?;
            let rows = data.fields_of(edit.id);
            let last = rows.last().map(|row| row.field.order());
            let field = ProjectField::create(parent, edit, input, rows.len() as i64, last)?;
            data.fields.set(field.id(), FieldRow::new(field.clone()));
            data.touch_project(edit.id, edit, "fields")?;
            Ok(field)
        })
    }

    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: FieldChange,
    ) -> DomainResult<ProjectField> {
        self.write(|data| {
            let parent = data.field_parent(edit.owner, project)?;
            let mut field = data
                .require_field(edit.owner, project, edit.id)?
                .field
                .clone();
            let live_count = match change {
                FieldChange::Delete { .. } => Some(
                    data.holders(edit.id)
                        .filter(|(task, _)| task.is_live())
                        .count() as u64,
                ),
                FieldChange::Update(_) => None,
            };
            field.apply(parent, edit, change, live_count)?;
            if field.record().revision() != edit.expected_revision {
                data.field_mut(edit.id)?.field = field.clone();
            }
            if field.record().is_deleted() {
                data.check_field_use(project, edit, field.field_type())?;
                data.touch_project(project, edit, "fields")?;
            }
            Ok(field)
        })
    }
}
