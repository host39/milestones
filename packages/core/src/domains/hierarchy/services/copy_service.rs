use std::collections::BTreeMap;
use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    DomainError, DomainResult, Edit, FieldService, FieldType, LabelFields, LabelScope,
    LabelService, NewField, NewView, OptionInput, PaginatedResult, PaginationOptions,
    ProjectFields, ProjectHeader, ProjectService, ProjectView, Schedule, TaskDetails, TaskFilter,
    ViewChange, ViewFilter, ViewLayout, ViewPatch, ViewService, WipLane, WipLimit, WorkFields,
    WorkHeader, WorkParent, WorkScope, WorkService,
};

/// Each task is written on its own, so a larger project would keep the request open too long.
pub const MAX_COPIED_TASKS: u64 = 500;

/// Copies a project of the caller, so that any project can serve as a template.
pub struct CopyService {
    pub projects: Arc<ProjectService>,
    pub fields: Arc<FieldService>,
    pub views: Arc<ViewService>,
    pub labels: Arc<LabelService>,
    pub work: Arc<WorkService>,
}

pub struct ProjectCopy {
    pub source: Uuid,
    pub title: String,
    pub goal_id: Option<Uuid>,
    pub schedule: Schedule,
    pub tasks: bool,
}

/// What the records of the first project are called in the copy.
#[derive(Default)]
struct Names {
    fields: BTreeMap<Uuid, Uuid>,
    options: BTreeMap<Uuid, Uuid>,
    labels: BTreeMap<Uuid, Uuid>,
}

impl Names {
    fn field(&self, id: Option<Uuid>) -> Option<Uuid> {
        id.and_then(|id| self.fields.get(&id).copied())
    }

    /// Filters, column widths and column lists name a field by its ID.
    fn text(&self, source: &str) -> String {
        self.fields
            .iter()
            .fold(source.to_owned(), |text, (old, new)| {
                text.replace(&old.to_string(), &new.to_string())
            })
    }

    fn lane(&self, lane: WipLane) -> Option<WipLane> {
        match lane {
            WipLane::SingleSelect(id) => self.options.get(&id).copied().map(WipLane::SingleSelect),
            WipLane::Iteration(_) => None,
            lane => Some(lane),
        }
    }
}

fn page(offset: usize) -> DomainResult<PaginationOptions> {
    Ok(PaginationOptions {
        limit: 100,
        offset: u32::try_from(offset)
            .map_err(|error| DomainError::internal("projects.copy.offset", error))?,
    })
}

fn edit(owner: Uuid, id: Uuid, expected_revision: i64) -> Edit {
    Edit {
        owner,
        actor: owner,
        id,
        expected_revision,
        at: Timestamp::now(),
    }
}

macro_rules! all {
    ($options:ident => $list:expr) => {{
        let mut items = Vec::new();
        loop {
            let $options = page(items.len())?;
            let next: PaginatedResult<_> = $list.await?;
            let done = next.items.is_empty();
            items.extend(next.items);
            if done || items.len() as u64 >= next.total {
                break items;
            }
        }
    }};
}

impl CopyService {
    /// Copies the look, fields, views and labels of a project, and on request its tasks as new
    /// work: Todo, without dates, people, custom values, comments, files or dependencies.
    pub async fn copy(&self, owner: Uuid, input: ProjectCopy) -> DomainResult<ProjectHeader> {
        let source = self.projects.get(owner, input.source).await?;
        let tasks = if input.tasks {
            self.tasks(owner, input.source).await?
        } else {
            Vec::new()
        };
        let fields = ProjectFields {
            title: input.title.clone(),
            schedule: input.schedule,
            archived: false,
            ..source.fields().clone()
        };
        let created = self
            .projects
            .create(owner, None, Timestamp::now(), input.goal_id, fields)
            .await?;
        let id = created.id();
        if let Err(error) = self.fill(owner, input.source, id, tasks).await {
            let revision = self.revision(owner, id).await?;
            self.projects.delete(edit(owner, id, revision)).await?;
            return Err(error);
        }
        self.projects.get(owner, id).await
    }

    async fn revision(&self, owner: Uuid, project: Uuid) -> DomainResult<i64> {
        let project = self.projects.get(owner, project).await?;
        Ok(project.record().revision())
    }

    async fn tasks(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Vec<(WorkHeader, Vec<WorkHeader>)>> {
        let parent = WorkParent::Project(project);
        let first = self.work.list(owner, parent, page(0)?).await?;
        let mut count = first.total;
        let mut result = Vec::new();
        if count <= MAX_COPIED_TASKS {
            for task in all!(options => self.work.list(owner, parent, options)) {
                let parent = WorkParent::Task {
                    project_id: project,
                    task_id: task.id(),
                };
                let subtasks = all!(options => self.work.list(owner, parent, options));
                count = count.saturating_add(subtasks.len() as u64);
                result.push((task, subtasks));
                if count > MAX_COPIED_TASKS {
                    break;
                }
            }
        }
        if count > MAX_COPIED_TASKS {
            return Err(DomainError::business_rule(
                "Copy this project without its tasks. It has more than 500 tasks and subtasks.",
                "COPY_LIMIT",
            ));
        }
        Ok(result)
    }

    async fn fill(
        &self,
        owner: Uuid,
        source: Uuid,
        target: Uuid,
        tasks: Vec<(WorkHeader, Vec<WorkHeader>)>,
    ) -> DomainResult<()> {
        let mut names = Names::default();
        self.copy_fields(owner, source, target, &mut names).await?;
        self.copy_labels(owner, source, target, &mut names).await?;
        self.copy_views(owner, source, target, &names).await?;
        let from = WorkParent::Project(source);
        let to = WorkParent::Project(target);
        for (task, subtasks) in tasks {
            let created = self.copy_work(owner, from, to, &task, &names).await?;
            let from = WorkParent::Task {
                project_id: source,
                task_id: task.id(),
            };
            let to = WorkParent::Task {
                project_id: target,
                task_id: created,
            };
            for subtask in subtasks {
                self.copy_work(owner, from, to, &subtask, &names).await?;
            }
        }
        Ok(())
    }

    async fn copy_fields(
        &self,
        owner: Uuid,
        source: Uuid,
        target: Uuid,
        names: &mut Names,
    ) -> DomainResult<()> {
        for field in all!(options => self.fields.list(owner, source, options)) {
            let input = NewField {
                title: field.title().to_owned(),
                field_type: field.field_type(),
                unit: field.unit().map(str::to_owned),
                order: Some(field.order()),
            };
            let project = edit(owner, target, self.revision(owner, target).await?);
            let created = self.fields.create(project, input).await?;
            names.fields.insert(field.id(), created.id());
            if field.field_type() != FieldType::SingleSelect {
                continue;
            }
            let (_, options) = self.fields.options(owner, source, field.id()).await?;
            if options.is_empty() {
                continue;
            }
            let inputs = options
                .iter()
                .map(|option| OptionInput {
                    id: None,
                    name: option.name.clone(),
                    color: option.color,
                    description: option.description.clone(),
                })
                .collect();
            let change = edit(owner, created.id(), created.record().revision());
            let (_, copies) = self.fields.replace_options(target, change, inputs).await?;
            let pairs = options.iter().zip(copies);
            names
                .options
                .extend(pairs.map(|(old, new)| (old.id, new.id)));
        }
        Ok(())
    }

    async fn copy_labels(
        &self,
        owner: Uuid,
        source: Uuid,
        target: Uuid,
        names: &mut Names,
    ) -> DomainResult<()> {
        let scope = LabelScope::Project(source);
        for label in all!(options => self.labels.list(owner, scope, options)) {
            let fields = LabelFields {
                name: label.name().to_owned(),
                color: label.color(),
                description: label.description().to_owned(),
            };
            let scope = LabelScope::Project(target);
            let created = self
                .labels
                .create(owner, scope, None, Timestamp::now(), fields)
                .await?;
            names.labels.insert(label.id(), created.id());
        }
        Ok(())
    }

    async fn copy_views(
        &self,
        owner: Uuid,
        source: Uuid,
        target: Uuid,
        names: &Names,
    ) -> DomainResult<()> {
        let defaults = all!(options => self.views.list(owner, target, options));
        for view in all!(options => self.views.list(owner, source, options)) {
            let input = NewView {
                title: view.title().to_owned(),
                layout: view.layout(),
                filter: names.text(view.filter()),
                sort: view.sort().clone(),
                order: Some(view.order()),
            };
            let project = edit(owner, target, self.revision(owner, target).await?);
            let mut created = self.views.create(project, None, input).await?;
            let patch = view_patch(&view, names);
            if patch != ViewPatch::default() {
                let change = edit(owner, created.id(), created.record().revision());
                created = self
                    .views
                    .change(target, change, ViewChange::update(patch))
                    .await?;
            }
            if view.layout() == ViewLayout::Board {
                self.copy_limits(owner, &view, &created, names).await?;
            }
        }
        for view in defaults {
            let change = edit(owner, view.id(), view.record().revision());
            self.views
                .change(target, change, ViewChange::Delete)
                .await?;
        }
        Ok(())
    }

    async fn copy_limits(
        &self,
        owner: Uuid,
        view: &ProjectView,
        created: &ProjectView,
        names: &Names,
    ) -> DomainResult<()> {
        let (_, status) = self
            .views
            .wip_status(
                owner,
                view.project_id(),
                view.id(),
                ViewFilter::Override(TaskFilter::default()),
            )
            .await?;
        let limits: Vec<WipLimit> = status
            .into_iter()
            .filter_map(|(limit, _)| {
                Some(WipLimit {
                    lane: names.lane(limit.lane)?,
                    max_items: limit.max_items,
                })
            })
            .collect();
        if !limits.is_empty() {
            let change = edit(owner, created.id(), created.record().revision());
            self.views
                .replace_wip(created.project_id(), change, limits)
                .await?;
        }
        Ok(())
    }

    async fn copy_work(
        &self,
        owner: Uuid,
        from: WorkParent,
        to: WorkParent,
        item: &WorkHeader,
        names: &Names,
    ) -> DomainResult<Uuid> {
        let revision = match to {
            WorkParent::Project(project) => self.revision(owner, project).await?,
            WorkParent::Task {
                project_id,
                task_id,
            } => {
                let project = WorkParent::Project(project_id);
                let task = self.work.get(owner, project, task_id).await?;
                task.record().revision()
            }
        };
        let fields = WorkFields {
            title: item.fields().title.clone(),
            order: item.fields().order,
            details: TaskDetails {
                schedule: Schedule::default(),
                tracked_minutes: None,
                ..item.fields().details.clone()
            },
        };
        let parent = edit(owner, to.id(), revision);
        let created = self.work.create(to, parent, None, fields).await?;
        let old = WorkScope {
            parent: from,
            item_id: item.id(),
        };
        let new = WorkScope {
            parent: to,
            item_id: created.id(),
        };
        for assignment in all!(options => self.labels.assignments(owner, old, options)) {
            let label = assignment.label_id();
            let label = names.labels.get(&label).copied().unwrap_or(label);
            self.labels
                .assign(owner, new, label, None, Timestamp::now())
                .await?;
        }
        Ok(created.id())
    }
}

/// Only what differs from a new view.
fn view_patch(view: &ProjectView, names: &Names) -> ViewPatch {
    let visible: Vec<Uuid> = view
        .visible_field_ids()
        .iter()
        .filter_map(|&id| names.field(Some(id)))
        .collect();
    let columns: Vec<String> = view
        .table_columns()
        .iter()
        .map(|column| names.text(column))
        .collect();
    let widths: BTreeMap<String, u16> = view
        .table_column_widths()
        .iter()
        .map(|(column, &width)| (names.text(column), width))
        .collect();
    let swimlane = view.board_swimlane();
    let grouping = view.table_grouping();
    ViewPatch {
        visible_field_ids: (!visible.is_empty()).then_some(visible),
        board_column_field_id: names.field(view.board_column_field_id()).map(Some),
        board_swimlane: (swimlane != Default::default()).then_some(swimlane),
        table_grouping: (grouping != Default::default()).then_some(grouping),
        table_column_widths: (!widths.is_empty()).then_some(widths),
        table_columns: (!columns.is_empty()).then_some(columns),
        roadmap_start_field_id: names.field(view.roadmap_start_field_id()).map(Some),
        roadmap_end_field_id: names.field(view.roadmap_end_field_id()).map(Some),
        ..ViewPatch::default()
    }
}
