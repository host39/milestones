use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use async_trait::async_trait;
use milestones_core::{
    AggregateBy, AggregateField, AggregateGroup, BoardSource, BoardTask, BoardTasks, ColumnLane,
    ColumnValue, DomainError, DomainResult, Edit, FieldType, FieldValue, Iteration,
    IterationProgress, MissingWipLimit, NewView, NumberSum, PaginatedResult, PaginationOptions,
    ProjectHeader, ProjectView, RoadmapEdit, RoadmapTask, SortDirection, TaskFilter, TaskMove,
    TaskPositions, TaskSort, TaskSortField, TaskStatus, TaskValues, ViewAggregates, ViewChange,
    ViewFilter, ViewLayout, ViewPatch, ViewRepository, ViewSort, ViewValues, WipLane, WipLimit,
    WorkFields, WorkHeader, WorkParent, WorkScope, cell_number, cell_text, stale, title_key,
};
use uuid::Uuid;

use crate::rows::{FieldRow, ViewRow, WorkRow};
use crate::store::{Data, Store, follow, is_live, page};
use crate::work::with_record;

fn custom_board_required() -> DomainError {
    DomainError::business_rule(
        "Choose a Board with a custom column field.",
        "CUSTOM_BOARD_REQUIRED",
    )
}

/// Unset values come last in both directions.
fn nulls_last<T: Ord>(left: Option<T>, right: Option<T>, direction: SortDirection) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => match direction {
            SortDirection::Asc => left.cmp(&right),
            SortDirection::Desc => right.cmp(&left),
        },
        (left, right) => left.is_none().cmp(&right.is_none()),
    }
}

/// A task with what its view sorts by.
struct Sorted<'a> {
    row: &'a WorkRow,
    title: String,
}

fn by_level(left: &Sorted<'_>, right: &Sorted<'_>, level: TaskSort) -> Ordering {
    let direction = level.direction;
    let [a, b] = [left.row, right.row].map(|row| &row.item);
    let [x, y] = [a, b].map(|item| &item.fields().details);
    match level.field {
        TaskSortField::Title => nulls_last(Some(&left.title), Some(&right.title), direction),
        TaskSortField::Status => nulls_last(Some(a.status()), Some(b.status()), direction),
        TaskSortField::Priority => nulls_last(Some(x.priority), Some(y.priority), direction),
        TaskSortField::Start => nulls_last(x.schedule.start(), y.schedule.start(), direction),
        TaskSortField::Due => nulls_last(x.schedule.end(), y.schedule.end(), direction),
    }
}

fn manual(view: Uuid, left: &WorkRow, right: &WorkRow) -> Ordering {
    let rank = |row: &WorkRow| row.ranks.get(&view).copied();
    nulls_last(rank(left), rank(right), SortDirection::Asc)
        .then_with(|| left.item.fields().order.cmp(&right.item.fields().order))
        .then_with(|| left.id().cmp(&right.id()))
}

fn sorted<'a>(view: Uuid, sort: &ViewSort, rows: Vec<&'a WorkRow>) -> Vec<&'a WorkRow> {
    let by_title = sort
        .levels()
        .iter()
        .any(|level| level.field == TaskSortField::Title);
    let mut rows: Vec<Sorted<'a>> = rows
        .into_iter()
        .map(|row| Sorted {
            row,
            title: if by_title {
                title_key(&row.item.fields().title)
            } else {
                String::new()
            },
        })
        .collect();
    rows.sort_by(|left, right| {
        sort.levels()
            .iter()
            .map(|&level| by_level(left, right, level))
            .find(|order| order.is_ne())
            .unwrap_or_else(|| manual(view, left.row, right.row))
    });
    rows.into_iter().map(|sorted| sorted.row).collect()
}

fn lane_value(value: Option<ColumnValue>) -> Option<FieldValue> {
    value.map(|value| match value {
        ColumnValue::Option(id) => FieldValue::SingleSelect(id),
        ColumnValue::Iteration(id) => FieldValue::Iteration(id),
    })
}

fn cell(field: &FieldRow, value: Option<&FieldValue>) -> Option<String> {
    match value? {
        FieldValue::Text(text) => Some(cell_text(text)),
        FieldValue::Number(number) => Some(cell_number(*number)),
        FieldValue::Date(date) => Some(date.to_string()),
        FieldValue::SingleSelect(id) => field
            .options
            .iter()
            .find(|option| option.id == *id)
            .map(|option| option.name.clone()),
        FieldValue::Iteration(id) => field
            .iteration(*id)
            .map(|item| Iteration::label(item.name.as_deref(), item.ordinal)),
    }
}

fn is_in_lane(row: &WorkRow, field: Option<Uuid>, lane: WipLane) -> bool {
    let value = field.and_then(|field| row.values.get(&field));
    match lane {
        WipLane::Status(status) => row.item.status() == status,
        WipLane::SingleSelect(id) => value == Some(&FieldValue::SingleSelect(id)),
        WipLane::Iteration(id) => value == Some(&FieldValue::Iteration(id)),
        WipLane::Unassigned => value.is_none(),
    }
}

impl Data {
    fn live_view(&self, owner: Uuid, project: Uuid, id: Uuid) -> Option<&ViewRow> {
        self.live_project(owner, project)?;
        self.views
            .get(id)
            .filter(|row| is_live(row.record(), owner) && row.view.project_id() == project)
    }

    fn require_view(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<&ViewRow> {
        self.live_view(owner, project, id)
            .ok_or_else(|| DomainError::not_found("View", id.to_string()))
    }

    /// Live views in the order the project shows them.
    fn views_of(&self, project: Uuid) -> Vec<&ViewRow> {
        let mut rows: Vec<&ViewRow> = self
            .views
            .values()
            .filter(|row| row.view.project_id() == project && !row.record().is_deleted())
            .collect();
        rows.sort_by_key(|row| (row.view.order(), row.view.id()));
        rows
    }

    fn view_parent(&self, owner: Uuid, project: Uuid) -> DomainResult<ProjectHeader> {
        Ok(self.require_project(owner, project)?.header.clone())
    }

    /// The view and the filter that applies: the one in the request, or the saved one.
    fn resolve_view(
        &self,
        owner: Uuid,
        project: Uuid,
        id: Uuid,
        filter: ViewFilter,
    ) -> DomainResult<(&ProjectView, TaskFilter)> {
        let view = &self.require_view(owner, project, id)?.view;
        let filter = filter.resolve(view.filter())?;
        self.require_filter_fields(project, &filter)?;
        Ok((view, filter))
    }

    /// The matching tasks of a project, in ID order.
    fn filtered(&self, owner: Uuid, project: Uuid, filter: &TaskFilter) -> Vec<&WorkRow> {
        let matcher = self.matcher(owner, project, filter);
        self.tasks_of(project)
            .filter(|row| matcher.matches(row))
            .collect()
    }

    fn view_tasks(
        &self,
        owner: Uuid,
        view: &ProjectView,
        filter: &TaskFilter,
        options: PaginationOptions,
    ) -> PaginatedResult<&WorkRow> {
        let rows = self.filtered(owner, view.project_id(), filter);
        page(sorted(view.id(), view.sort(), rows), options, |row| row)
    }

    fn check_sources(&self, view: &ProjectView, previous: [Option<Uuid>; 3]) -> DomainResult<()> {
        let sources = [
            (view.board_column_field_id(), "boardColumnFieldId"),
            (view.roadmap_start_field_id(), "roadmapStartFieldId"),
            (view.roadmap_end_field_id(), "roadmapEndFieldId"),
        ];
        for ((field, property), original) in sources.into_iter().zip(previous) {
            let Some(id) = field.filter(|_| field != original) else {
                continue;
            };
            let owner = view.record().owner();
            let kind = self
                .require_field(owner, view.project_id(), id)?
                .field
                .field_type();
            let (valid, message) = if property == "boardColumnFieldId" {
                (
                    matches!(kind, FieldType::SingleSelect | FieldType::Iteration),
                    "Choose a single-select or iteration field.",
                )
            } else {
                (kind == FieldType::Date, "Choose a Date field.")
            };
            if !valid {
                return Err(DomainError::validation(message).with_field(property));
            }
        }
        Ok(())
    }

    fn check_visible(&self, view: &ProjectView) -> DomainResult<()> {
        let owner = view.record().owner();
        if view
            .visible_field_ids()
            .iter()
            .any(|&id| self.live_field(owner, view.project_id(), id).is_none())
        {
            return Err(
                DomainError::validation("Choose live fields from this project.")
                    .with_field("visibleFieldIds"),
            );
        }
        Ok(())
    }

    fn change_view(
        &mut self,
        project: Uuid,
        edit: Edit,
        change: ViewChange,
    ) -> DomainResult<ProjectView> {
        let parent = self.view_parent(edit.owner, project)?;
        let row = self.require_view(edit.owner, project, edit.id)?;
        let limited = !row.limits.is_empty();
        let old = row.view.clone();
        let mut view = old.clone();
        let live = self.views_of(project).len() as i64;
        let checks_filter = matches!(&change, ViewChange::Update(patch) if patch.filter.is_some());
        let advances = view.apply(&parent, edit, change, live)?;
        let previous = [
            old.board_column_field_id(),
            old.roadmap_start_field_id(),
            old.roadmap_end_field_id(),
        ];
        self.check_sources(&view, previous)?;
        if checks_filter {
            self.require_filter_fields(project, &view.parsed_filter()?)?;
        }
        let deleted = view.record().is_deleted();
        if !deleted
            && limited
            && (view.layout() != old.layout() || view.board_column_field_id() != previous[0])
        {
            return Err(DomainError::business_rule(
                "Clear WIP limits before changing columns or layout.",
                "WIP_LIMITS_IN_USE",
            ));
        }
        if !deleted && view.visible_field_ids() != old.visible_field_ids() {
            self.check_visible(&view)?;
        }
        if view.record().revision() != edit.expected_revision
            && let Some(row) = self.views.edit(edit.id)
        {
            row.view = view.clone();
            if deleted {
                row.limits.clear();
            }
        }
        if deleted {
            self.edit_ranks(edit.id, |_| None);
        }
        if advances {
            self.touch_project(project, edit, "views")?;
        }
        Ok(view)
    }

    /// Replaces the ranks a view has, wherever there is one.
    fn edit_ranks(&mut self, view: Uuid, next: impl Fn(i64) -> Option<(Uuid, i64)>) {
        let ranked: Vec<(Uuid, i64)> = self
            .work
            .values()
            .filter_map(|row| Some((row.id(), *row.ranks.get(&view)?)))
            .collect();
        for (task, rank) in ranked {
            if let Some(row) = self.work.edit(task) {
                match next(rank) {
                    Some((view, rank)) => row.ranks.insert(view, rank),
                    None => row.ranks.remove(&view),
                };
            }
        }
    }

    /// Puts a task between two others. Reports whether it moved.
    fn write_order(
        &mut self,
        project: Uuid,
        view: Uuid,
        movement: TaskMove,
        in_lane: impl Fn(&WorkRow) -> bool,
    ) -> DomainResult<bool> {
        let mut lane: Vec<&WorkRow> = self.tasks_of(project).filter(|row| in_lane(row)).collect();
        lane.sort_by(|left, right| manual(view, left, right));
        let mut positions = TaskPositions::default();
        let mut peers = Vec::with_capacity(lane.len());
        for (slot, row) in (1..).zip(&lane) {
            let rank = row.ranks.get(&view).copied();
            if row.id() == movement.task_id {
                positions.current = Some(slot);
            } else {
                peers.push(row.id());
            }
            if Some(row.id()) == movement.previous_id {
                positions.previous = Some(slot);
                positions.previous_rank = rank;
            }
            if Some(row.id()) == movement.next_id {
                positions.next = Some(slot);
                positions.next_rank = rank;
            }
        }
        positions.peers = peers.len() as i64;
        let Some(plan) = movement.placement(positions)? else {
            return Ok(false);
        };
        if let Some(step) = plan.spacing {
            for (slot, id) in (1..).zip(peers) {
                if let Some(row) = self.work.edit(id) {
                    row.ranks.insert(view, slot * step);
                }
            }
        }
        if let Some(row) = self.work.edit(movement.task_id) {
            row.ranks.insert(view, plan.rank);
        }
        Ok(true)
    }

    fn live_task(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<&WorkRow> {
        let scope = WorkScope {
            parent: WorkParent::Project(project),
            item_id: id,
        };
        self.live_work(owner, scope)
            .ok_or_else(|| DomainError::not_found("Task", id.to_string()))
    }

    fn place_task(
        &mut self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
        column: Option<ColumnLane>,
    ) -> DomainResult<ProjectView> {
        let parent = self.view_parent(edit.owner, project)?;
        let mut view = self
            .require_view(edit.owner, project, edit.id)?
            .view
            .clone();
        let task = self
            .live_task(edit.owner, project, movement.task_id)?
            .item
            .clone();
        let task_edit = movement.task_edit(edit);
        if let Some(column) = column {
            movement.column_destination(&parent, &view, edit, *task.record(), column)?;
            let field = self.require_field(edit.owner, project, column.field_id)?;
            if field.record().revision() != column.field_revision {
                return Err(stale());
            }
            let value = lane_value(column.value);
            let moved = self.write_order(project, view.id(), movement, |row| {
                row.values.get(&column.field_id) == value.as_ref()
            })?;
            if moved {
                // Ranks and the column value are on the tasks. Only the owner writes the view.
                if edit.actor == edit.owner {
                    self.advance_view(&mut view, edit)?;
                }
                let custom =
                    self.write_value(project, column.field_id, task_edit, value.as_ref())?;
                self.finish_values(task_edit, false, false, custom)?;
            }
            return Ok(view);
        }
        let status = movement.destination(&parent, &view, edit, *task.record(), task.status())?;
        let moved = self.write_order(project, view.id(), movement, |row| {
            status.is_none_or(|status| row.item.status() == status)
        })?;
        if moved && edit.actor == edit.owner {
            self.advance_view(&mut view, edit)?;
        }
        if moved && let Some(status) = status.filter(|status| *status != task.status()) {
            self.set_status(project, task_edit, task, status)?;
        }
        Ok(view)
    }

    fn set_status(
        &mut self,
        project: Uuid,
        edit: Edit,
        mut task: WorkHeader,
        status: TaskStatus,
    ) -> DomainResult<()> {
        let fields = task.fields().clone();
        task.update(edit, fields, status)?;
        self.save_item(WorkParent::Project(project), edit, &task)
    }

    fn advance_view(&mut self, view: &mut ProjectView, edit: Edit) -> DomainResult<()> {
        view.advance_revision(edit)?;
        self.views.edit(edit.id).ok_or_else(stale)?.view = view.clone();
        Ok(())
    }

    fn set_dates(&mut self, project: Uuid, edit: Edit, dates: RoadmapEdit) -> DomainResult<i64> {
        let parent = self.view_parent(edit.owner, project)?;
        let view = self
            .require_view(edit.owner, project, edit.id)?
            .view
            .clone();
        let task = self
            .live_task(edit.owner, project, dates.task_id)?
            .item
            .clone();
        let current = task.fields().details.schedule;
        let next = dates.resolve(&parent, &view, edit, &task)?;
        self.check_sources(&view, [None; 3])?;
        let task_edit = dates.task_edit(edit);
        let start = view.roadmap_start_field_id();
        let end = view.roadmap_end_field_id().filter(|id| Some(*id) != start);
        let mut custom = false;
        for (field, date) in [(start, dates.start), (end, dates.end)] {
            if let Some(field) = field {
                let value = date.map(FieldValue::Date);
                custom |= self.write_value(project, field, task_edit, value.as_ref())?;
            }
        }
        if current != next {
            let mut fields: WorkFields = task.fields().clone();
            fields.details.schedule = next;
            let item = WorkHeader::restore(*task.record(), fields, task.status())?;
            let row = self.work.edit(task.id()).ok_or_else(stale)?;
            row.item = with_record(
                &item.with_assignees(task.assignees().to_vec()),
                *task.record(),
            )?;
        }
        self.finish_values(
            task_edit,
            current.start() != next.start(),
            current.end() != next.end(),
            custom,
        )
    }

    fn check_lane(&self, view: &ProjectView, limit: WipLimit) -> DomainResult<()> {
        let field = view.board_column_field_id();
        if !limit.lane.supports(field.is_some()) {
            return Err(
                DomainError::validation("Choose a column from this Board.").with_field("limits")
            );
        }
        let row = field.and_then(|id| self.fields.get(id));
        let missing = match limit.lane {
            WipLane::SingleSelect(id) => (!row.is_some_and(|row| row.has_option(id))).then_some(id),
            WipLane::Iteration(id) => row
                .is_none_or(|row| row.iteration(id).is_none())
                .then_some(id),
            _ => None,
        };
        missing.map_or(Ok(()), |id| {
            Err(DomainError::not_found("Board column", id.to_string()))
        })
    }

    fn replace_wip(
        &mut self,
        project: Uuid,
        edit: Edit,
        limits: Vec<WipLimit>,
    ) -> DomainResult<i64> {
        self.view_parent(edit.owner, project)?
            .require_view_edit(edit.owner)?;
        let row = self.require_view(edit.owner, project, edit.id)?;
        row.view.check_revision(edit)?;
        row.view.require_board()?;
        if row.limits == limits {
            return Ok(row.view.record().revision());
        }
        for &limit in &limits {
            self.check_lane(&row.view, limit)?;
        }
        self.save_wip(row.view.clone(), edit, limits)
    }

    fn remove_missing_wip(
        &mut self,
        project: Uuid,
        edit: Edit,
        missing: MissingWipLimit,
    ) -> DomainResult<i64> {
        self.view_parent(edit.owner, project)?
            .require_view_edit(edit.owner)?;
        let row = self.require_view(edit.owner, project, edit.id)?;
        row.view.check_revision(edit)?;
        row.view.require_board()?;
        let field_id = row
            .view
            .board_column_field_id()
            .ok_or_else(custom_board_required)?;
        let field = self.require_field(edit.owner, project, field_id)?;
        if field.record().revision() != missing.field_revision {
            return Err(stale());
        }
        if field.field.field_type() != FieldType::SingleSelect
            || field.has_option(missing.option_id)
        {
            return Err(DomainError::business_rule(
                "Only a limit for an unavailable single-select option can be removed here.",
                "WIP_LIMIT_NOT_REPAIRABLE",
            ));
        }
        let lane = WipLane::SingleSelect(missing.option_id);
        let limits: Vec<_> = row
            .limits
            .iter()
            .copied()
            .filter(|limit| limit.lane != lane)
            .collect();
        if limits.len() == row.limits.len() {
            return Err(DomainError::not_found(
                "Board limit",
                missing.option_id.to_string(),
            ));
        }
        self.save_wip(row.view.clone(), edit, limits)
    }

    fn save_wip(
        &mut self,
        mut view: ProjectView,
        edit: Edit,
        limits: Vec<WipLimit>,
    ) -> DomainResult<i64> {
        self.advance_view(&mut view, edit)?;
        self.views.edit(edit.id).ok_or_else(stale)?.limits = limits;
        self.touch_project(view.project_id(), edit, "views")?;
        Ok(view.record().revision())
    }

    fn sum(
        &self,
        rows: &[&WorkRow],
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<ViewAggregates> {
        let mut overall = NumberSum::default();
        let mut groups = BTreeMap::<AggregateGroup, NumberSum>::new();
        for row in rows {
            let details = &row.item.fields().details;
            let value = match field {
                AggregateField::Estimate => details.estimate.map(|estimate| estimate.points()),
                AggregateField::Number(id) => match row.values.get(&id) {
                    Some(FieldValue::Number(number)) => Some(*number),
                    _ => None,
                },
            };
            overall.add(value)?;
            let group = match group_by {
                None => continue,
                Some(AggregateBy::Status) => AggregateGroup::Status(row.item.status()),
                Some(AggregateBy::Priority) => AggregateGroup::Priority(details.priority),
            };
            groups.entry(group).or_default().add(value)?;
        }
        Ok(ViewAggregates {
            overall: overall.finish()?,
            groups: groups
                .into_iter()
                .map(|(group, sum)| Ok((group, sum.finish()?)))
                .collect::<DomainResult<_>>()?,
        })
    }

    fn iteration_progress(&self, project: Uuid, rows: &[&WorkRow]) -> Vec<IterationProgress> {
        let mut counts: HashMap<(Uuid, Uuid), (u64, u64)> = HashMap::new();
        for row in rows {
            for (field, value) in &row.values {
                if let FieldValue::Iteration(id) = value {
                    let (planned, done) = counts.entry((*field, *id)).or_default();
                    *planned += 1;
                    *done += u64::from(row.item.status() == TaskStatus::Done);
                }
            }
        }
        let mut cycles: Vec<IterationProgress> = self
            .fields_of(project)
            .into_iter()
            .flat_map(|row| row.iterations.iter().map(move |item| (&row.field, item)))
            .map(|(field, item)| {
                let (planned, done) = counts
                    .get(&(field.id(), item.id))
                    .copied()
                    .unwrap_or_default();
                IterationProgress {
                    field_id: field.id(),
                    field_title: field.title().to_owned(),
                    iteration: item.clone(),
                    planned,
                    done,
                }
            })
            .collect();
        cycles.sort_by(|left, right| {
            let (a, b) = (&left.iteration, &right.iteration);
            b.first_date
                .cmp(&a.first_date)
                .then_with(|| left.field_id.cmp(&right.field_id))
                .then_with(|| b.ordinal.cmp(&a.ordinal))
        });
        cycles
    }
}

#[async_trait]
impl ViewRepository for Store {
    async fn field_values(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        tasks: &[Uuid],
    ) -> DomainResult<(i64, ViewValues)> {
        self.read(|data| {
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            let fields: Vec<&FieldRow> = data
                .fields_of(project)
                .into_iter()
                .filter(|row| view.visible_field_ids().contains(&row.field.id()))
                .collect();
            if fields.is_empty() || fields.len() > 100 || view.layout() == ViewLayout::Roadmap {
                return Err(DomainError::business_rule(
                    "Select visible fields on a Table or Board.",
                    "VISIBLE_FIELDS_REQUIRED",
                ));
            }
            ViewValues::check_size(tasks.len(), fields.len())?;
            let board_field_revision = view
                .board_column_field_id()
                .map(|id| data.require_field(owner, project, id))
                .transpose()?
                .map(|row| row.record().revision());
            let items = data
                .filtered(owner, project, &filter)
                .into_iter()
                .filter(|row| tasks.contains(&row.id()))
                .map(|row| TaskValues {
                    task_id: row.id(),
                    task_revision: row.record().revision(),
                    values: fields
                        .iter()
                        .map(|field| cell(field, row.values.get(&field.field.id())))
                        .collect(),
                })
                .collect();
            Ok((
                view.record().revision(),
                ViewValues {
                    board_field_revision,
                    fields: fields.into_iter().map(|row| row.field.clone()).collect(),
                    items,
                },
            ))
        })
    }

    async fn tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        options: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)> {
        self.read(|data| {
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            let tasks = data.view_tasks(owner, view, &filter, options);
            Ok((
                view.record().revision(),
                PaginatedResult {
                    items: tasks
                        .items
                        .into_iter()
                        .map(|row| row.item.clone())
                        .collect(),
                    total: tasks.total,
                },
            ))
        })
    }

    async fn roadmap_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        options: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<RoadmapTask>)> {
        self.read(|data| {
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            if view.layout() != ViewLayout::Roadmap {
                return Err(DomainError::business_rule(
                    "Choose a Roadmap to read effective dates.",
                    "ROADMAP_REQUIRED",
                ));
            }
            let tasks = data.view_tasks(owner, view, &filter, options);
            let date = |row: &WorkRow, field: Option<Uuid>, native| match field {
                Some(id) => row.date_value(id),
                None => native,
            };
            let items = tasks
                .items
                .into_iter()
                .map(|row| {
                    let schedule = row.item.fields().details.schedule;
                    RoadmapTask {
                        task: row.item.clone(),
                        start: date(row, view.roadmap_start_field_id(), schedule.start()),
                        end: date(row, view.roadmap_end_field_id(), schedule.end()),
                    }
                })
                .collect();
            Ok((
                view.record().revision(),
                PaginatedResult {
                    items,
                    total: tasks.total,
                },
            ))
        })
    }

    async fn board_tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        options: PaginationOptions,
    ) -> DomainResult<(i64, BoardTasks)> {
        self.read(|data| {
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            let field_id = view
                .board_column_field_id()
                .filter(|_| view.layout() == ViewLayout::Board)
                .ok_or_else(custom_board_required)?;
            let field = data.require_field(owner, project, field_id)?;
            let source = match field.field.field_type() {
                FieldType::SingleSelect => BoardSource::SingleSelect(field.options.clone()),
                FieldType::Iteration => BoardSource::Iteration,
                _ => return Err(custom_board_required()),
            };
            let tasks = data.view_tasks(owner, view, &filter, options);
            let items = tasks
                .items
                .into_iter()
                .map(|row| BoardTask {
                    task: row.item.clone(),
                    column_id: match row.values.get(&field_id) {
                        Some(FieldValue::SingleSelect(id)) => {
                            Some(*id).filter(|id| field.has_option(*id))
                        }
                        Some(FieldValue::Iteration(id)) => Some(*id),
                        _ => None,
                    },
                })
                .collect();
            Ok((
                view.record().revision(),
                BoardTasks {
                    field_id,
                    field_revision: field.record().revision(),
                    source,
                    page: PaginatedResult {
                        items,
                        total: tasks.total,
                    },
                },
            ))
        })
    }

    async fn aggregates(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<(i64, ViewAggregates)> {
        self.read(|data| {
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            if let AggregateField::Number(id) = field
                && data
                    .live_field(owner, project, id)
                    .is_none_or(|row| row.field.field_type() != FieldType::Number)
            {
                return Err(DomainError::validation(
                    "Choose a live Number field from this project.",
                )
                .with_field("field"));
            }
            let rows = data.filtered(owner, project, &filter);
            Ok((view.record().revision(), data.sum(&rows, field, group_by)?))
        })
    }

    async fn iteration_progress(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        options: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<IterationProgress>)> {
        self.read(|data| {
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            let rows = data.filtered(owner, project, &filter);
            let cycles = data.iteration_progress(project, &rows);
            Ok((
                view.record().revision(),
                page(cycles, options, |cycle| cycle),
            ))
        })
    }

    async fn set_dates(&self, project: Uuid, edit: Edit, dates: RoadmapEdit) -> DomainResult<i64> {
        self.write(|data| data.set_dates(project, edit, dates))
    }

    async fn move_task(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
    ) -> DomainResult<ProjectView> {
        self.write(|data| data.place_task(project, edit, movement, None))
    }

    async fn move_column(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
        lane: ColumnLane,
    ) -> DomainResult<ProjectView> {
        self.write(|data| data.place_task(project, edit, movement, Some(lane)))
    }

    async fn wip_status(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
    ) -> DomainResult<(i64, Vec<(WipLimit, u64)>)> {
        self.read(|data| {
            let row = data.require_view(owner, project, view)?;
            row.view.require_board()?;
            let (view, filter) = data.resolve_view(owner, project, view, filter)?;
            let tasks = data.filtered(owner, project, &filter);
            let columns = row
                .limits
                .iter()
                .map(|limit| {
                    let count = tasks
                        .iter()
                        .filter(|task| is_in_lane(task, view.board_column_field_id(), limit.lane))
                        .count();
                    (*limit, count as u64)
                })
                .collect();
            Ok((view.record().revision(), columns))
        })
    }

    async fn replace_wip(
        &self,
        project: Uuid,
        edit: Edit,
        limits: Vec<WipLimit>,
    ) -> DomainResult<i64> {
        self.write(|data| data.replace_wip(project, edit, limits))
    }

    async fn remove_missing_wip(
        &self,
        project: Uuid,
        edit: Edit,
        missing: MissingWipLimit,
    ) -> DomainResult<i64> {
        self.write(|data| data.remove_missing_wip(project, edit, missing))
    }

    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectView>> {
        self.read(|data| {
            data.require_project(owner, project)?;
            Ok(page(data.views_of(project), options, |row| {
                row.view.clone()
            }))
        })
    }

    async fn get(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<Option<ProjectView>> {
        Ok(self.read(|data| {
            data.live_view(owner, project, id)
                .map(|row| row.view.clone())
        }))
    }

    async fn create(
        &self,
        edit: Edit,
        id: Option<Uuid>,
        input: NewView,
    ) -> DomainResult<ProjectView> {
        self.write(|data| {
            let parent = data.view_parent(edit.owner, edit.id)?;
            let last = data.views_of(edit.id).last().map(|row| row.view.order());
            let view = ProjectView::create(&parent, edit, id, input, last)?;
            data.require_filter_fields(edit.id, &view.parsed_filter()?)?;
            data.require_new_id(view.id())?;
            data.views.set(
                view.id(),
                ViewRow {
                    view: view.clone(),
                    limits: Vec::new(),
                },
            );
            data.touch_project(edit.id, edit, "views")?;
            Ok(view)
        })
    }

    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: ViewChange,
    ) -> DomainResult<ProjectView> {
        self.write(|data| data.change_view(project, edit, change))
    }

    async fn duplicate(&self, project: Uuid, edit: Edit) -> DomainResult<ProjectView> {
        self.write(|data| {
            let parent = data.view_parent(edit.owner, project)?;
            let source = data.require_view(edit.owner, project, edit.id)?.clone();
            let last = data
                .views_of(project)
                .last()
                .map_or(0, |row| row.view.order());
            let view = source.view.duplicate(&parent, edit, last)?;
            data.views.set(
                view.id(),
                ViewRow {
                    view: view.clone(),
                    limits: source.limits,
                },
            );
            data.edit_ranks(edit.id, |rank| Some((view.id(), rank)));
            data.touch_project(project, edit, "views")?;
            Ok(view)
        })
    }

    async fn move_view(&self, edit: Edit, view: Uuid, earlier: bool) -> DomainResult<()> {
        self.write(|data| {
            let parent = data.view_parent(edit.owner, edit.id)?;
            let views: Vec<(Uuid, u32)> = data
                .views_of(edit.id)
                .into_iter()
                .map(|row| (row.view.id(), row.view.order()))
                .collect();
            let live = views.len() as i64;
            let changes = parent.move_view(edit, view, earlier, views)?;
            if changes.is_empty() {
                return Ok(());
            }
            for (id, order) in changes {
                let row = data.views.edit(id).ok_or_else(stale)?;
                let patch = ViewPatch {
                    order: Some(order),
                    ..ViewPatch::default()
                };
                let edit = follow(edit, row.view.record());
                row.view
                    .apply(&parent, edit, ViewChange::update(patch), live)
                    .map_err(|_| stale())?;
            }
            data.touch_project(edit.id, edit, "views")
        })
    }
}
