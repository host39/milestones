use milestones_core::{DomainError, DomainResult, ProjectProgressSample};
use uuid::Uuid;

use crate::repositories::PgProjectRepository;

impl PgProjectRepository {
    /// Preserve the first observation per project and UTC day.
    pub async fn capture_progress(&self) -> DomainResult<()> {
        sqlx::query(include_str!("capture_progress.sql"))
            .execute(&self.pool)
            .await
            .map_err(|error| {
                DomainError::internal("database.projects.capture_progress.failed", error)
            })?;
        Ok(())
    }

    pub(crate) async fn read_progress_history(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Option<Vec<ProjectProgressSample>>> {
        let rows = sqlx::query_as::<_, (Option<String>, Option<i64>, Option<i64>)>(include_str!(
            "progress_history.sql"
        ))
        .bind(owner)
        .bind(project)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| {
            DomainError::internal("database.projects.progress_history.failed", error)
        })?;
        if rows.is_empty() {
            return Ok(None);
        }
        // The left join distinguishes a live project without observations from a missing one.
        let samples = rows
            .into_iter()
            .filter_map(|(day, done, total)| match (day, done, total) {
                (Some(day), Some(done), Some(total)) => Some(ProjectProgressSample {
                    day,
                    done: done as u64,
                    total: total as u64,
                }),
                _ => None,
            })
            .collect();
        Ok(Some(samples))
    }
}
