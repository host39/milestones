use std::collections::BTreeMap;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    DomainError, DomainResult, ProjectFields, ProjectHeader, ProjectService, Record, Schedule,
};

/// The hosted planner can copy this many tasks and subtasks in one transaction.
pub const MAX_COPIED_TASKS: u64 = 500;

pub struct ProjectCopy {
    pub source: Uuid,
    pub title: String,
    pub goal_id: Option<Uuid>,
    pub schedule: Schedule,
    pub tasks: bool,
}

/// Both adapters recheck the source revision and goal, then create the whole copy in one write.
pub struct CopyPlan {
    pub source: Uuid,
    pub revision: i64,
    pub project: ProjectHeader,
    pub tasks: bool,
}

impl CopyPlan {
    pub fn check_count(count: u64, limit: u64) -> DomainResult<()> {
        if count > limit {
            return Err(DomainError::business_rule(
                format!(
                    "Copy this project without its tasks. It has more than {limit} tasks and subtasks."
                ),
                "COPY_LIMIT",
            ));
        }
        Ok(())
    }

    /// Filters, table column names and widths can all contain project-specific IDs.
    pub fn remap(text: &str, names: &BTreeMap<Uuid, Uuid>) -> String {
        names.iter().fold(text.to_owned(), |text, (old, new)| {
            text.replace(&old.to_string(), &new.to_string())
        })
    }
}

impl ProjectService {
    pub async fn copy(&self, owner: Uuid, input: ProjectCopy) -> DomainResult<ProjectHeader> {
        let source = self.get(owner, input.source).await?;
        let goal = self.goal(owner, input.goal_id).await?;
        let fields = ProjectFields {
            title: input.title,
            schedule: input.schedule,
            archived: false,
            ..source.fields().clone()
        };
        let record = Record::new(owner, None, instant(Timestamp::now())?)?;
        let plan = CopyPlan {
            source: input.source,
            revision: source.record().revision(),
            project: ProjectHeader::new(record, goal.as_ref(), fields)?,
            tasks: input.tasks,
        };
        self.projects.copy(&plan).await?;
        Ok(plan.project)
    }
}
