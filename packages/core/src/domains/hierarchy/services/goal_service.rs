use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    DomainError, DomainResult, Edit, Goal, GoalRepository, PaginatedResult, PaginationOptions,
    Presentation, Record,
};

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

    pub async fn list(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Goal>> {
        self.goals.list(owner, page).await
    }

    pub async fn update(
        &self,
        edit: Edit,
        title: &str,
        presentation: Presentation,
        order: u32,
    ) -> DomainResult<Goal> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut goal = self.get(edit.owner, edit.id).await?;
        goal.update(edit, title, presentation, order)?;
        if goal.record().revision() != edit.expected_revision {
            self.goals.save(edit, &goal).await?;
        }
        Ok(goal)
    }

    pub async fn delete(&self, edit: Edit) -> DomainResult<()> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        let mut goal = self.get(edit.owner, edit.id).await?;
        goal.delete(edit)?;
        self.goals.save(edit, &goal).await
    }
}
