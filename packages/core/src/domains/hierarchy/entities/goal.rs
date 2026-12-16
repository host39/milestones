use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{DomainResult, Project, ProjectStatus};

#[derive(Debug)]
pub struct Goal {
    id: Uuid,
    title: String,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct ProjectCounts {
    pub open: usize,
    pub in_progress: usize,
    pub completed: usize,
}

impl Goal {
    pub fn new(name: &str) -> DomainResult<Self> {
        Ok(Self {
            id: Uuid::now_v7(),
            title: title(name)?,
        })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn counts(&self, projects: &[Project]) -> ProjectCounts {
        let mut counts = ProjectCounts::default();
        for project in projects.iter().filter(|p| p.goal_id() == Some(self.id)) {
            match project.status() {
                ProjectStatus::Open => counts.open += 1,
                ProjectStatus::InProgress => counts.in_progress += 1,
                ProjectStatus::Completed => counts.completed += 1,
            }
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{Progress, TaskStatus};

    #[test]
    fn health_counts_each_project_once_as_work_changes() -> DomainResult<()> {
        let health = Goal::new("Health")?;
        let home = Goal::new("Home")?;
        let mut physical = Project::new("Physical Health", Some(&health))?;
        let exercise = physical.add_task("Exercise")?;
        let warmup = physical.add_subtask(exercise, "Warm up")?;
        physical.set_subtask_status(exercise, warmup, TaskStatus::Done)?;
        assert_eq!(
            physical.tasks()[0].progress(),
            Progress { done: 1, total: 1 }
        );
        assert_eq!(physical.progress(), Progress { done: 0, total: 1 });
        physical.set_task_status(exercise, TaskStatus::Done)?;

        let mut mental = Project::new("Mental Health", Some(&health))?;
        mental.move_to(ProjectStatus::InProgress)?;
        let mut projects = [
            physical,
            mental,
            Project::new("Sleep", Some(&health))?,
            Project::new("Garden", Some(&home))?,
            Project::new("Inbox", None)?,
        ];

        assert_eq!(health.counts(&[]), ProjectCounts::default());
        assert_eq!(
            health.counts(&projects),
            ProjectCounts {
                open: 1,
                in_progress: 1,
                completed: 1
            }
        );
        projects[0].add_task("Stretch")?;
        assert_eq!(
            health.counts(&projects),
            ProjectCounts {
                open: 1,
                in_progress: 2,
                completed: 0
            }
        );
        Ok(())
    }
}
