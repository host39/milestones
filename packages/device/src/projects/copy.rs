//! Stage the template in a single Store::write so failure cannot leave pending fragments.

use std::collections::BTreeMap;

use milestones_core::{
    CopyPlan, DomainResult, Label, LabelAssignment, LabelFields, LabelScope, ProjectField,
    ProjectView, Record, Schedule, WipLane, WorkHeader, WorkParent, WorkScope, stale,
};
use uuid::Uuid;

use crate::rows::{FieldRow, ViewRow, WorkRow};
use crate::store::{Data, is_live};

const MAX_COPIED_TASKS_ON_DEVICE: u64 = 1_200;

#[derive(Default)]
struct Names {
    fields: BTreeMap<Uuid, Uuid>,
    options: BTreeMap<(Uuid, Uuid), Uuid>,
    views: BTreeMap<Uuid, Uuid>,
    work: BTreeMap<Uuid, Uuid>,
}

impl Names {
    fn view(&self, source: &ViewRow, record: Record, project: Uuid) -> DomainResult<ViewRow> {
        let old = &source.view;
        let field = |id: Option<Uuid>| id.and_then(|id| self.fields.get(&id).copied());
        let text = |value: &str| CopyPlan::remap(value, &self.fields);
        let visible = old
            .visible_field_ids()
            .iter()
            .filter_map(|id| field(Some(*id)))
            .collect();
        let columns = old.table_columns().iter().map(|name| text(name)).collect();
        let widths = old
            .table_column_widths()
            .iter()
            .map(|(key, value)| (text(key), *value))
            .collect();
        let view = ProjectView::restore(
            record,
            project,
            old.title(),
            old.layout(),
            &text(old.filter()),
            old.sort().clone(),
            old.order(),
        )?
        .restore_visible_fields(visible)?
        .restore_board_column(field(old.board_column_field_id()))?
        .restore_board_swimlane(old.board_swimlane())?
        .restore_table_grouping(old.table_grouping())?
        .restore_table_columns(columns)?
        .restore_table_column_widths(widths)?
        .restore_roadmap_dates(
            field(old.roadmap_start_field_id()),
            field(old.roadmap_end_field_id()),
        )?;
        let limits = source
            .limits
            .iter()
            .filter_map(|limit| {
                let mut limit = *limit;
                limit.lane = match limit.lane {
                    WipLane::SingleSelect(id) => {
                        let key = (old.board_column_field_id()?, id);
                        WipLane::SingleSelect(*self.options.get(&key)?)
                    }
                    WipLane::Iteration(_) => return None,
                    lane => lane,
                };
                Some(limit)
            })
            .collect();
        Ok(ViewRow { view, limits })
    }

    fn parent(&self, parent: WorkParent, project_id: Uuid) -> DomainResult<WorkParent> {
        Ok(match parent {
            WorkParent::Project(_) => WorkParent::Project(project_id),
            WorkParent::Task { task_id, .. } => WorkParent::Task {
                project_id,
                task_id: *self.work.get(&task_id).ok_or_else(stale)?,
            },
        })
    }
}

/// A new record of the copy, made when the project was.
fn fresh(plan: &CopyPlan) -> DomainResult<Record> {
    let project = plan.project.record();
    Record::new(project.owner(), None, project.created_at())
}

fn is_copied(plan: &CopyPlan, record: &Record, project: Uuid) -> bool {
    project == plan.source && is_live(record, plan.project.record().owner())
}

impl Data {
    pub(super) fn copy_project(&mut self, plan: &CopyPlan) -> DomainResult<()> {
        let source = self.require_project(plan.project.record().owner(), plan.source)?;
        if source.record().revision() != plan.revision {
            return Err(stale());
        }
        let excluded = source.assistant_excluded;
        self.insert_project(&plan.project, excluded)?;
        let mut names = Names::default();
        self.copy_fields(plan, &mut names)?;
        self.copy_labels(plan, &mut names)?;
        self.copy_views(plan, &mut names)?;
        if plan.tasks {
            self.copy_work(plan, &mut names)?;
            self.copy_assignments(plan, &names)?;
        }
        Ok(())
    }

    fn copy_fields(&mut self, plan: &CopyPlan, names: &mut Names) -> DomainResult<()> {
        let fields: Vec<_> = self
            .fields
            .values()
            .filter(|row| is_copied(plan, row.record(), row.field.project_id()))
            .cloned()
            .collect();
        for row in fields {
            let old = row.field;
            let field = ProjectField::restore(
                fresh(plan)?,
                plan.project.id(),
                old.title(),
                old.field_type(),
                old.unit(),
                old.order(),
            )?;
            names.fields.insert(old.id(), field.id());
            let mut options = row.options;
            for option in &mut options {
                let new = milestones_core::clock::identifier();
                names.options.insert((old.id(), option.id), new);
                option.id = new;
            }
            self.fields.set(
                field.id(),
                FieldRow {
                    field,
                    options,
                    retired: Vec::new(),
                    iterations: Vec::new(),
                    schedule: None,
                },
            );
        }
        Ok(())
    }

    fn copy_labels(&mut self, plan: &CopyPlan, names: &mut Names) -> DomainResult<()> {
        let labels: Vec<_> = self
            .labels
            .values()
            .filter(|label| {
                label.scope() == LabelScope::Project(plan.source)
                    && is_live(label.record(), plan.project.record().owner())
            })
            .cloned()
            .collect();
        for label in labels {
            let fields = LabelFields {
                name: label.name().to_owned(),
                color: label.color(),
                description: label.description().to_owned(),
            };
            let copy =
                Label::restore(fresh(plan)?, LabelScope::Project(plan.project.id()), fields)?;
            names.fields.insert(label.id(), copy.id());
            self.labels.set(copy.id(), copy);
        }
        Ok(())
    }

    fn copy_views(&mut self, plan: &CopyPlan, names: &mut Names) -> DomainResult<()> {
        let views: Vec<_> = self
            .views
            .values()
            .filter(|row| is_copied(plan, row.record(), row.view.project_id()))
            .cloned()
            .collect();
        for row in views {
            let copy = names.view(&row, fresh(plan)?, plan.project.id())?;
            names.views.insert(row.view.id(), copy.view.id());
            self.views.set(copy.view.id(), copy);
        }
        Ok(())
    }

    fn copy_work(&mut self, plan: &CopyPlan, names: &mut Names) -> DomainResult<()> {
        // Name every task first. A subtask's ID may sort before its parent's.
        let work: Vec<_> = self
            .work
            .values()
            .filter(|row| is_copied(plan, row.record(), row.parent.project_id()))
            .take(MAX_COPIED_TASKS_ON_DEVICE as usize + 1)
            .cloned()
            .collect();
        CopyPlan::check_count(work.len() as u64, MAX_COPIED_TASKS_ON_DEVICE)?;
        for row in &work {
            names
                .work
                .insert(row.id(), milestones_core::clock::identifier());
        }
        for row in work {
            let parent = names.parent(row.parent, plan.project.id())?;
            let record = Record::new(
                plan.project.record().owner(),
                Some(names.work[&row.id()]),
                plan.project.record().created_at(),
            )?;
            let mut fields = row.item.fields().clone();
            fields.details.schedule = Schedule::default();
            fields.details.tracked_minutes = None;
            let mut copy = WorkRow::new(parent, WorkHeader::new(record, fields)?);
            for (view, rank) in row.ranks {
                if let Some(id) = names.views.get(&view) {
                    copy.ranks.insert(*id, rank);
                }
            }
            self.log(
                &record,
                plan.project.record().owner(),
                &[
                    "title",
                    "description",
                    "status",
                    "priority",
                    "estimate",
                    "trackedMinutes",
                    "order",
                    "start",
                    "end",
                ],
            );
            self.work.set(copy.id(), copy);
        }
        Ok(())
    }

    fn copy_assignments(&mut self, plan: &CopyPlan, names: &Names) -> DomainResult<()> {
        let assignments: Vec<_> = self
            .assignments
            .values()
            .filter(|row| is_copied(plan, row.record(), row.scope().parent.project_id()))
            .cloned()
            .collect();
        for link in assignments {
            let old = link.scope();
            let scope = WorkScope {
                parent: names.parent(old.parent, plan.project.id())?,
                item_id: *names.work.get(&old.item_id).ok_or_else(stale)?,
            };
            let label = names
                .fields
                .get(&link.label_id())
                .copied()
                .unwrap_or(link.label_id());
            let copy = LabelAssignment::new(fresh(plan)?, scope, label);
            self.assignments.set(copy.id(), copy);
        }
        Ok(())
    }
}
