use std::collections::HashSet;

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Edit, Label, LabelAssignment, LabelRepository, LabelScope,
    PaginatedResult, PaginationOptions, WorkScope, stale, validate_create, validate_save,
};
use uuid::Uuid;

use crate::store::{Data, Store, is_live, page, require_current};

fn missing(work: WorkScope) -> DomainError {
    DomainError::not_found("Work item", work.item_id.to_string())
}

impl Data {
    pub(crate) fn assign_label(
        &mut self,
        owner: Uuid,
        assignment: &LabelAssignment,
    ) -> DomainResult<()> {
        validate_create(owner, assignment.record(), "label assignment")?;
        let work = assignment.scope();
        let project = work.parent.project_id();
        self.require_project(owner, project)?;
        let label = self
            .live_label(owner, assignment.label_id())
            .ok_or_else(|| DomainError::not_found("Label", assignment.label_id().to_string()))?;
        self.live_work(owner, work).ok_or_else(|| missing(work))?;
        label.scope().require_project(project)?;
        self.require_new_id(assignment.id())?;
        if self
            .assignments_of(owner, work)
            .any(|row| row.label_id() == assignment.label_id())
        {
            return Err(DomainError::business_rule(
                "This label is already assigned.",
                "DUPLICATE_ASSIGNMENT",
            ));
        }
        self.assignments.set(assignment.id(), assignment.clone());
        Ok(())
    }

    fn live_label(&self, owner: Uuid, id: Uuid) -> Option<&Label> {
        self.labels
            .get(id)
            .filter(|label| is_live(label.record(), owner))
    }

    fn require_label_scope(&self, owner: Uuid, scope: LabelScope) -> DomainResult<()> {
        match scope {
            LabelScope::Shared => Ok(()),
            LabelScope::Project(id) => self.require_project(owner, id).map(|_| ()),
        }
    }

    fn label_page(
        &self,
        owner: Uuid,
        scopes: &[LabelScope],
        used_in: Option<Uuid>,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>> {
        for &scope in scopes {
            self.require_label_scope(owner, scope)?;
        }
        let used = used_in.map(|project| {
            self.assignments
                .values()
                .filter(|row| {
                    row.scope().parent.project_id() == project
                        && is_live(row.record(), owner)
                        && self.live_work(owner, row.scope()).is_some()
                })
                .map(LabelAssignment::label_id)
                .collect::<HashSet<_>>()
        });
        let labels = self
            .labels
            .values()
            .filter(|label| is_live(label.record(), owner) && scopes.contains(&label.scope()))
            .filter(|label| used.as_ref().is_none_or(|ids| ids.contains(&label.id())))
            .collect();
        Ok(page(labels, options, Label::clone))
    }

    fn assignments_of(
        &self,
        owner: Uuid,
        work: WorkScope,
    ) -> impl Iterator<Item = &LabelAssignment> {
        self.assignments
            .values()
            .filter(move |row| is_live(row.record(), owner) && row.scope() == work)
    }
}

#[async_trait]
impl LabelRepository for Store {
    async fn create(&self, owner: Uuid, label: &Label) -> DomainResult<()> {
        validate_create(owner, label.record(), "label")?;
        self.write(|data| {
            data.require_label_scope(owner, label.scope())?;
            data.require_new_id(label.id())?;
            data.labels.set(label.id(), label.clone());
            Ok(())
        })
    }

    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Label>> {
        Ok(self.read(|data| {
            data.live_label(owner, id)
                .filter(|label| data.require_label_scope(owner, label.scope()).is_ok())
                .cloned()
        }))
    }

    async fn list(
        &self,
        owner: Uuid,
        scope: LabelScope,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>> {
        self.read(|data| data.label_page(owner, &[scope], None, options))
    }

    async fn available(
        &self,
        owner: Uuid,
        project_id: Uuid,
        used_only: bool,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>> {
        let scopes = [LabelScope::Project(project_id), LabelScope::Shared];
        self.read(|data| data.label_page(owner, &scopes, used_only.then_some(project_id), options))
    }

    async fn save(&self, edit: Edit, label: &Label) -> DomainResult<()> {
        validate_save(edit, label.record(), "label")?;
        self.write(|data| {
            data.require_label_scope(edit.owner, label.scope())?;
            let row = data.labels.edit(edit.id).ok_or_else(stale)?;
            require_current(row.record(), edit, label.record())?;
            if row.scope() != label.scope() {
                return Err(stale());
            }
            *row = label.clone();
            if label.record().is_deleted() {
                data.delete_assignments_of(edit, edit.id)?;
            }
            Ok(())
        })
    }

    async fn assign(&self, owner: Uuid, assignment: &LabelAssignment) -> DomainResult<()> {
        self.write(|data| data.assign_label(owner, assignment))
    }

    async fn assignments(
        &self,
        owner: Uuid,
        work: WorkScope,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LabelAssignment>> {
        self.read(|data| {
            data.live_work(owner, work).ok_or_else(|| missing(work))?;
            let rows = data.assignments_of(owner, work).collect();
            Ok(page(rows, options, LabelAssignment::clone))
        })
    }

    async fn unassign(&self, work: WorkScope, edit: Edit) -> DomainResult<()> {
        self.write(|data| {
            data.require_project(edit.owner, work.parent.project_id())?;
            data.assignments
                .edit(edit.id)
                .filter(|row| is_live(row.record(), edit.owner) && row.scope() == work)
                .ok_or_else(|| DomainError::not_found("Label assignment", edit.id.to_string()))?
                .delete(edit)
        })
    }
}
