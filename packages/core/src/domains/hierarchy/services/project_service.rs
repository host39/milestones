use std::sync::Arc;

use jiff::{Timestamp, civil::Date};
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    Activity, DomainError, DomainResult, Edit, Goal, GoalService, PaginatedResult,
    PaginationOptions, Presentation, ProjectCounts, ProjectFields, ProjectFilter, ProjectGrant,
    ProjectHeader, ProjectProgress, ProjectProgressSample, ProjectReader, ProjectRepository,
    ProjectScope, ProjectStatus, Record, Schedule, SharedProject, SharedTask, VersionedSharedTask,
    ViewLayout, WeightedProgress,
};

/// An omitted field is retained. Explicitly clear a link, color or date with Some(None).
#[derive(Default)]
pub struct ProjectPatch {
    pub goal_id: Option<Option<Uuid>>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<Option<[u8; 3]>>,
    pub readme: Option<String>,
    pub start: Option<Option<Date>>,
    pub end: Option<Option<Date>>,
    pub archived: Option<bool>,
    pub status: Option<ProjectStatus>,
}

impl ProjectPatch {
    fn merge(self, current: &ProjectFields) -> DomainResult<ProjectFields> {
        let presentation = &current.presentation;
        Ok(ProjectFields {
            title: self.title.unwrap_or_else(|| current.title.clone()),
            presentation: Presentation {
                description: self
                    .description
                    .unwrap_or_else(|| presentation.description.clone()),
                icon: self.icon.unwrap_or_else(|| presentation.icon.clone()),
                color: self.color.unwrap_or(presentation.color),
            },
            readme: self.readme.unwrap_or_else(|| current.readme.clone()),
            schedule: Schedule::new(
                self.start.unwrap_or(current.schedule.start()),
                self.end.unwrap_or(current.schedule.end()),
            )?,
            archived: self.archived.unwrap_or(current.archived),
        })
    }
}

pub struct ProjectService {
    goals: Arc<GoalService>,
    projects: Arc<dyn ProjectRepository>,
}

impl ProjectService {
    pub fn new(projects: Arc<dyn ProjectRepository>, goals: Arc<GoalService>) -> Self {
        Self { projects, goals }
    }

    async fn goal(&self, owner: Uuid, id: Option<Uuid>) -> DomainResult<Option<Goal>> {
        match id {
            Some(id) => self.goals.get(owner, id).await.map(Some),
            None => Ok(None),
        }
    }

    pub async fn create(
        &self,
        owner: Uuid,
        client_id: Option<Uuid>,
        at: Timestamp,
        goal_id: Option<Uuid>,
        fields: ProjectFields,
    ) -> DomainResult<ProjectHeader> {
        self.create_with_layout(owner, client_id, at, goal_id, fields, ViewLayout::default())
            .await
    }

    pub async fn create_with_layout(
        &self,
        owner: Uuid,
        client_id: Option<Uuid>,
        at: Timestamp,
        goal_id: Option<Uuid>,
        fields: ProjectFields,
        first: ViewLayout,
    ) -> DomainResult<ProjectHeader> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        let goal = self.goal(owner, goal_id).await?;
        let project = ProjectHeader::new(record, goal.as_ref(), fields)?;
        self.projects.create(owner, &project, first).await?;
        Ok(project)
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<ProjectHeader> {
        self.projects
            .get(owner, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Project", id.to_string()))
    }

    pub async fn shared(&self, reader: Uuid, id: Uuid) -> DomainResult<SharedProject> {
        self.projects
            .shared(reader, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Project", id.to_string()))
    }

    pub async fn list_shared(
        &self,
        reader: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SharedProject>> {
        self.projects.list_shared(reader, page).await
    }

    /// Check ownership before looking up a recipient in the account provider.
    pub async fn check_reader(&self, owner: Uuid, project: Uuid, reader: Uuid) -> DomainResult<()> {
        let owned = self.get(owner, project).await?;
        if owned.fields().archived {
            return Err(DomainError::not_found("Project", project.to_string()));
        }
        if owner == reader {
            return Err(DomainError::validation("Choose another account.").with_field("readerId"));
        }
        Ok(())
    }

    pub async fn list_shared_tasks(
        &self,
        reader: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<(PaginatedResult<SharedTask>, bool)> {
        self.projects.list_shared_tasks(reader, project, page).await
    }

    pub async fn shared_task_for_editing(
        &self,
        actor: Uuid,
        project: Uuid,
        task: Uuid,
    ) -> DomainResult<VersionedSharedTask> {
        self.projects
            .shared_task_for_editing(actor, project, task)
            .await
    }

    pub async fn list_readers(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectReader>> {
        self.projects.list_readers(owner, project, page).await
    }

    pub async fn grant_read(
        &self,
        owner: Uuid,
        project: Uuid,
        reader: Uuid,
        grant: ProjectGrant,
    ) -> DomainResult<()> {
        self.projects
            .grant_read(owner, project, reader, grant)
            .await
    }

    pub async fn revoke_read(&self, owner: Uuid, project: Uuid, reader: Uuid) -> DomainResult<()> {
        self.projects.revoke_read(owner, project, reader).await
    }

    pub async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.projects.activity(owner, id, page).await
    }

    pub async fn list(
        &self,
        owner: Uuid,
        scope: ProjectScope,
        archived: bool,
        filter: &ProjectFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectHeader>> {
        if let ProjectScope::Goals(ids) = &scope
            && !(1..=50).contains(&ids.len())
        {
            return Err(DomainError::validation("Select 1 to 50 goals.").with_field("goalIds"));
        }
        self.projects
            .list(owner, scope, archived, filter, page)
            .await
    }

    pub async fn counts(&self, owner: Uuid, goal_id: Uuid) -> DomainResult<ProjectCounts> {
        self.projects.counts(owner, goal_id, false).await
    }

    pub async fn assistant_counts(&self, owner: Uuid, goal: Uuid) -> DomainResult<ProjectCounts> {
        self.projects.counts(owner, goal, true).await
    }

    pub async fn assistant_excluded(&self, owner: Uuid, project: Uuid) -> DomainResult<bool> {
        self.projects
            .assistant_excluded(owner, project)
            .await?
            .ok_or_else(|| DomainError::not_found("Project", project.to_string()))
    }

    pub async fn set_assistant_excluded(
        &self,
        owner: Uuid,
        project: Uuid,
        excluded: bool,
    ) -> DomainResult<bool> {
        self.projects
            .set_assistant_excluded(owner, project, excluded)
            .await?
            .ok_or_else(|| DomainError::not_found("Project", project.to_string()))
    }

    pub async fn list_progress(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectProgress>> {
        self.projects.list_progress(owner, page).await
    }

    /// Returns None when the project has no live top-level tasks with positive estimates.
    pub async fn progress_history(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Vec<ProjectProgressSample>> {
        self.projects
            .progress_history(owner, project)
            .await?
            .ok_or_else(|| DomainError::not_found("Project", project.to_string()))
    }

    pub async fn weighted_progress(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<WeightedProgress>> {
        self.projects.weighted_progress(owner, id).await
    }

    pub async fn update(&self, edit: Edit, patch: ProjectPatch) -> DomainResult<ProjectHeader> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut project = self.get(edit.owner, edit.id).await?;
        project.record().checked(edit, false)?;
        let previous = project.goal_id();
        let link = patch.goal_id;
        let status = patch.status.unwrap_or(project.status());
        let fields = patch.merge(project.fields())?;
        let goal = self.goal(edit.owner, link.flatten()).await?;
        project.update(edit, link.map(|_| goal.as_ref()), fields, status)?;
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
