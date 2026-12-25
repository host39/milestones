use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::{input_text, instant};
use crate::{
    Activity, DomainError, DomainResult, Edit, Goal, GoalFilter, GoalRepository, PaginatedResult,
    PaginationOptions, Presentation, Record,
};

/// Omitted fields retain their stored values. A supplied color can also be cleared.
#[derive(Default)]
pub struct GoalPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<Option<[u8; 3]>>,
    pub order: Option<u32>,
}

pub struct GoalService {
    goals: Arc<dyn GoalRepository>,
}

impl GoalService {
    pub fn new(goals: Arc<dyn GoalRepository>) -> Self {
        Self { goals }
    }

    pub async fn create(
        &self,
        owner: Uuid,
        client_id: Option<Uuid>,
        at: Timestamp,
        title: &str,
        presentation: Presentation,
        order: u32,
    ) -> DomainResult<Goal> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        input_text("description", Some(&presentation.description))?;
        input_text("icon", Some(&presentation.icon))?;
        let goal = Goal::restore(record, title, presentation, order)?;
        self.goals.create(owner, &goal).await?;
        Ok(goal)
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Goal> {
        self.goals
            .get(owner, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Goal", id.to_string()))
    }

    pub async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.goals.activity(owner, id, page).await
    }

    pub async fn list(
        &self,
        owner: Uuid,
        filter: &GoalFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Goal>> {
        self.goals.list(owner, filter, page).await
    }

    pub async fn update(&self, edit: Edit, patch: GoalPatch) -> DomainResult<Goal> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut goal = self.get(edit.owner, edit.id).await?;
        let edit = edit.following(goal.record());
        input_text("description", patch.description.as_deref())?;
        input_text("icon", patch.icon.as_deref())?;
        let fields = goal.presentation();
        let presentation = Presentation {
            description: patch
                .description
                .unwrap_or_else(|| fields.description.clone()),
            icon: patch.icon.unwrap_or_else(|| fields.icon.clone()),
            color: patch.color.unwrap_or(fields.color),
        };
        let title = patch.title.unwrap_or_else(|| goal.title().to_owned());
        goal.update(
            edit,
            &title,
            presentation,
            patch.order.unwrap_or(goal.order()),
        )?;
        if goal.record().revision() != edit.expected_revision {
            self.goals.save(edit, &goal).await?;
        }
        Ok(goal)
    }

    pub async fn delete(&self, edit: Edit) -> DomainResult<()> {
        self.delete_checked(edit, None).await
    }

    pub async fn delete_checked(
        &self,
        edit: Edit,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut goal = self.get(edit.owner, edit.id).await?;
        let edit = edit.following(goal.record());
        goal.delete(edit)?;
        self.goals.save_checked(edit, &goal, unchanged_since).await
    }
}
