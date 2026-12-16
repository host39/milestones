use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    DomainError, DomainResult, Edit, Goal, PaginatedResult, PaginationOptions, ProjectCounts,
    ProjectFields, ProjectHeader, ProjectRepository, ProjectScope, ProjectStatus, Record,
    WeightedProgress,
};

pub struct ProjectService {
    projects: Arc<dyn ProjectRepository>,
}

impl ProjectService {
    pub fn new(projects: Arc<dyn ProjectRepository>) -> Self {
        Self { projects }
    }

    pub async fn create(
        &self,
        owner: Uuid,
        client_id: Option<Uuid>,
        at: Timestamp,
        goal: Option<&Goal>,
        fields: ProjectFields,
    ) -> DomainResult<ProjectHeader> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        let project = ProjectHeader::new(record, goal, fields)?;
        self.projects.create(owner, &project).await?;
        Ok(project)
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<ProjectHeader> {
        self.projects
            .get(owner, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Project", id.to_string()))
    }

    pub async fn list(
        &self,
        owner: Uuid,
        scope: ProjectScope,
        archived: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectHeader>> {
        self.projects.list(owner, scope, archived, page).await
    }

    pub async fn counts(&self, owner: Uuid, goal_id: Uuid) -> DomainResult<ProjectCounts> {
        self.projects.counts(owner, goal_id).await
    }

    /// Returns None when the project has no live top-level tasks with positive estimates.
    pub async fn weighted_progress(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<WeightedProgress>> {
        self.projects.weighted_progress(owner, id).await
    }

    pub async fn update(
        &self,
        edit: Edit,
        goal: Option<&Goal>,
        fields: ProjectFields,
        status: ProjectStatus,
    ) -> DomainResult<ProjectHeader> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut project = self.get(edit.owner, edit.id).await?;
        let previous = project.goal_id();
        project.update(edit, goal, fields, status)?;
        if project.record().revision() != edit.expected_revision {
            self.projects.save(edit, previous, &project).await?;
        }
        Ok(project)
    }

    pub async fn delete(&self, edit: Edit) -> DomainResult<()> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut project = self.get(edit.owner, edit.id).await?;
        project.delete(edit)?;
        self.projects.save(edit, project.goal_id(), &project).await
    }
}
