use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{DomainResult, Presentation, Project, ProjectStatus};

#[derive(Debug)]
pub struct Goal {
    id: Uuid,
    title: String,
    presentation: Presentation,
    order: u32,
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
            presentation: Presentation::default(),
            order: 0,
        })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn presentation(&self) -> &Presentation {
        &self.presentation
    }

    pub fn set_presentation(&mut self, presentation: Presentation) {
        self.presentation = presentation;
    }

    pub fn order(&self) -> u32 {
        self.order
    }

    pub fn set_order(&mut self, order: u32) {
        self.order = order;
    }

    pub fn counts(&self, projects: &[Project]) -> ProjectCounts {
        let mut counts = ProjectCounts::default();
        for project in projects
            .iter()
            .filter(|p| !p.is_archived() && p.goal_id() == Some(self.id))
        {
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
    fn goal_and_project_keep_separate_presentations() -> DomainResult<()> {
        let mut goal = Goal::new("Health")?;
        goal.set_order(2);
        goal.set_presentation(Presentation {
            description: "Move **daily**".into(),
            icon: "heart".into(),
            color: Some([15, 118, 110]),
        });
        let mut project = Project::new("Race", Some(&goal))?;
        project.set_presentation(Presentation {
            description: "Run a 5k".into(),
            icon: "flag".into(),
            color: None,
        });
        project.set_readme("# Training plan".into());
        assert_eq!(goal.order(), 2);
        assert_eq!(goal.presentation().color, Some([15, 118, 110]));
        assert_eq!(goal.presentation().description, "Move **daily**");
        assert_eq!(project.presentation().icon, "flag");
        assert_eq!(project.presentation().description, "Run a 5k");
        assert_eq!(project.readme(), "# Training plan");
        Ok(())
    }

    #[test]
    fn archiving_hides_projects_without_losing_their_state() -> DomainResult<()> {
        let goal = Goal::new("Health")?;
        let mut project = Project::new("Race", Some(&goal))?;
        let task = project.add_task("Training")?;
        project.set_archived(true);
        assert_eq!(
            goal.counts(std::slice::from_ref(&project)),
            ProjectCounts::default()
        );
        project.set_archived(false);
        assert_eq!(goal.counts(std::slice::from_ref(&project)).open, 1);
        project.set_task_status(task, TaskStatus::Done)?;
        project.set_archived(true);
        assert_eq!(
            goal.counts(std::slice::from_ref(&project)),
            ProjectCounts::default()
        );
        project.set_archived(false);
        assert_eq!(goal.counts(std::slice::from_ref(&project)).completed, 1);
        assert_eq!(project.progress(), Progress { done: 1, total: 1 });
        Ok(())
    }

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
