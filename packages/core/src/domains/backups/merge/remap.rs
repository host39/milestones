//! Rename a validated, detached graph. Option and iteration IDs are scoped to
//! their field. External links, names, descriptions and dates are not records.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use crate::{
    Attachment, AttachmentFields, AttachmentScope, BackupTombstone, Dependency, DependencyId,
    Label, LabelAssignment, LabelFields, LabelScope, MergePlan, ProjectField, ProjectHeader,
    ProjectView, Record, TaskFilter, WorkParent, WorkScope,
};

struct Names<'a>(&'a BTreeMap<Uuid, Uuid>);

impl Names<'_> {
    fn id(&self, old: Uuid) -> Uuid {
        self.0.get(&old).copied().unwrap_or(old)
    }

    fn record(&self, old: &Record) -> Option<Record> {
        Record::restore(
            old.owner(),
            self.id(old.id()),
            old.created_at(),
            old.updated_at(),
            old.revision(),
            old.deleted_at(),
        )
        .ok()
    }

    fn parent(&self, parent: WorkParent) -> WorkParent {
        match parent {
            WorkParent::Project(project) => WorkParent::Project(self.id(project)),
            WorkParent::Task {
                project_id,
                task_id,
            } => WorkParent::Task {
                project_id: self.id(project_id),
                task_id: self.id(task_id),
            },
        }
    }

    fn work(&self, scope: WorkScope) -> WorkScope {
        WorkScope {
            item_id: self.id(scope.item_id),
            parent: self.parent(scope.parent),
        }
    }

    fn endpoint(&self, end: DependencyId) -> DependencyId {
        match end {
            DependencyId::Project(id) => DependencyId::Project(self.id(id)),
            DependencyId::Task(id) => DependencyId::Task(self.id(id)),
            DependencyId::Subtask(id) => DependencyId::Subtask(self.id(id)),
        }
    }

    fn label(&self, old: &Label) -> Option<Label> {
        let scope = match old.scope() {
            LabelScope::Shared => LabelScope::Shared,
            LabelScope::Project(project) => LabelScope::Project(self.id(project)),
        };
        Label::restore_with_links(
            self.record(old.record())?,
            scope,
            LabelFields {
                name: old.name().to_owned(),
                description: old.description().to_owned(),
                color: old.color(),
            },
            old.links().clone(),
        )
        .ok()
    }

    fn tombstone(&self, tombstone: &mut BackupTombstone) -> Option<()> {
        let record = match tombstone {
            BackupTombstone::Goal(record) | BackupTombstone::Project(record) => record,
            BackupTombstone::Work(parent, record) => {
                *parent = self.parent(*parent);
                record
            }
        };
        *record = self.record(record)?;
        Some(())
    }

    fn view(&self, old: &ProjectView, fields: &BTreeMap<Uuid, Uuid>) -> Option<ProjectView> {
        let column = |key: &str| {
            Uuid::parse_str(key)
                .ok()
                .and_then(|id| fields.get(&id))
                .map_or_else(|| key.to_owned(), Uuid::to_string)
        };
        let visible = old
            .visible_field_ids()
            .iter()
            .map(|id| self.id(*id))
            .collect();
        let widths = old
            .table_column_widths()
            .iter()
            .map(|(key, width)| (column(key), *width))
            .collect();
        let columns = old.table_columns().iter().map(|key| column(key)).collect();
        let field = |value: Option<Uuid>| value.map(|id| self.id(id));
        let filter = TaskFilter::remap_fields(old.filter(), old.record().updated_at(), fields)?;
        ProjectView::restore(
            self.record(old.record())?,
            self.id(old.project_id()),
            old.title(),
            old.layout(),
            &filter,
            old.sort().clone(),
            old.order(),
        )
        .ok()?
        .restore_visible_fields(visible)
        .ok()?
        .restore_table_columns(columns)
        .ok()?
        .restore_table_column_widths(widths)
        .ok()?
        .restore_table_grouping(old.table_grouping())
        .ok()?
        .restore_board_column(field(old.board_column_field_id()))
        .ok()?
        .restore_board_swimlane(old.board_swimlane())
        .ok()?
        .restore_roadmap_dates(
            field(old.roadmap_start_field_id()),
            field(old.roadmap_end_field_id()),
        )
        .ok()
    }
}

impl MergePlan {
    /// Only rename existing record IDs, with a different unused UUID for every
    /// source. Revalidate the whole graph before handing it to the transaction.
    pub fn reassign(self, ids: &BTreeMap<Uuid, Uuid>) -> Option<Self> {
        if ids.is_empty() {
            return Some(self);
        }
        let mut used = BTreeSet::new();
        for (old, new) in ids {
            if !self.records.contains_key(old)
                || self.records.contains_key(new)
                || !used.insert(*new)
            {
                return None;
            }
        }
        let mut data = self.draft;
        let names = Names(ids);
        let id = |old| names.id(old);
        let fields = ids
            .iter()
            .filter(|(old, _)| data.fields.contains_key(old))
            .map(|(old, new)| (*old, *new))
            .collect();

        for goal in &mut data.goals {
            *goal = goal.clone().with_record(names.record(goal.record())?);
        }
        for project in &mut data.projects {
            *project = ProjectHeader::restore(
                names.record(project.record())?,
                project.goal_id().map(id),
                project.fields().clone(),
                project.status(),
            )
            .ok()?;
        }
        for view in &mut data.views {
            *view = names.view(view, &fields)?;
        }
        for limit in &mut data.wip_limits {
            limit.project = id(limit.project);
            limit.view = id(limit.view);
        }
        for (old, mut field) in std::mem::take(&mut data.fields) {
            let source = &field.definition;
            field.definition = ProjectField::restore(
                names.record(source.record())?,
                id(source.project_id()),
                source.title(),
                source.field_type(),
                source.unit(),
                source.order(),
            )
            .ok()?;
            field.values = field
                .values
                .into_iter()
                .map(|(task, value)| (id(task), value))
                .collect();
            data.fields.insert(id(old), field);
        }
        for (parent, item) in &mut data.work {
            *parent = names.parent(*parent);
            *item = item.clone().with_record(names.record(item.record())?);
        }
        data.work_links = data
            .work_links
            .into_iter()
            .map(|(item, links)| (id(item), links))
            .collect();
        for label in &mut data.labels {
            *label = names.label(label)?;
        }
        for assignment in &mut data.assignments {
            *assignment = LabelAssignment::new(
                names.record(assignment.record())?,
                names.work(assignment.scope()),
                id(assignment.label_id()),
            );
        }
        for edge in &mut data.dependencies {
            *edge = Dependency::restore(
                names.record(edge.record())?,
                names.endpoint(edge.blocker()),
                names.endpoint(edge.blocked()),
            )
            .ok()?;
        }
        for (scope, file) in &mut data.attachments {
            *scope = match *scope {
                AttachmentScope::Goal(goal) => AttachmentScope::Goal(id(goal)),
                AttachmentScope::Work(work) => AttachmentScope::Work(names.work(work)),
            };
            *file = Attachment::restore(
                names.record(file.record())?,
                scope.target(),
                AttachmentFields {
                    file_name: file.file_name().to_owned(),
                    media_type: file.media_type().to_owned(),
                    byte_size: file.byte_size(),
                },
            )
            .ok()?;
        }
        for rank in &mut data.ranks {
            rank.project = id(rank.project);
            rank.view = id(rank.view);
            rank.task = id(rank.task);
        }
        for event in &mut data.history {
            event.id = id(event.id);
        }
        for tombstone in &mut data.tombstones {
            names.tombstone(tombstone)?;
        }
        data.validate(self.owner)
    }
}
