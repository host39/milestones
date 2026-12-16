use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{DomainError, DomainResult, Goal, Progress, Task, TaskStatus};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectStatus {
    Open,
    InProgress,
    Completed,
}

#[derive(Debug)]
pub struct Project {
    id: Uuid,
    goal_id: Option<Uuid>,
    title: String,
    status: ProjectStatus,
    tasks: Vec<Task>,
}

impl Project {
    pub fn new(name: &str, goal: Option<&Goal>) -> DomainResult<Self> {
        Ok(Self {
            id: Uuid::now_v7(),
            goal_id: goal.map(Goal::id),
            title: title(name)?,
            status: ProjectStatus::Open,
            tasks: Vec::new(),
        })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn goal_id(&self) -> Option<Uuid> {
        self.goal_id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> ProjectStatus {
        self.status
    }

    /// Moving a project between planning columns never changes any task.
    pub fn move_to(&mut self, status: ProjectStatus) -> DomainResult<()> {
        if self.status != status
            && (status == ProjectStatus::Completed || self.status == ProjectStatus::Completed)
        {
            return Err(DomainError::business_rule(
                "Complete all tasks to finish a project, or add or reopen a task to resume it.",
                "PROJECT_COMPLETION",
            ));
        }
        self.status = status;
        Ok(())
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn progress(&self) -> Progress {
        Progress::count(self.tasks.iter().map(Task::status))
    }

    pub fn add_task(&mut self, name: &str) -> DomainResult<Uuid> {
        let task = Task::new(name)?;
        let id = task.id();
        self.tasks.push(task);
        self.update_status();
        Ok(id)
    }

    pub fn remove_task(&mut self, id: Uuid) -> DomainResult<()> {
        let index = self
            .tasks
            .iter()
            .position(|task| task.id() == id)
            .ok_or_else(|| DomainError::not_found("Task", id.to_string()))?;
        self.tasks.remove(index);
        self.update_status();
        Ok(())
    }

    pub fn set_task_status(&mut self, id: Uuid, status: TaskStatus) -> DomainResult<()> {
        self.task_mut(id)?.set_status(status);
        self.update_status();
        Ok(())
    }

    pub fn set_tracked_minutes(&mut self, id: Uuid, minutes: Option<u32>) -> DomainResult<()> {
        self.task_mut(id)?.set_tracked_minutes(minutes);
        Ok(())
    }

    pub fn add_subtask(&mut self, task_id: Uuid, name: &str) -> DomainResult<Uuid> {
        self.task_mut(task_id)?.add_subtask(name)
    }

    pub fn set_subtask_status(
        &mut self,
        task_id: Uuid,
        id: Uuid,
        status: TaskStatus,
    ) -> DomainResult<()> {
        self.task_mut(task_id)?.set_subtask_status(id, status)
    }

    fn task_mut(&mut self, id: Uuid) -> DomainResult<&mut Task> {
        self.tasks
            .iter_mut()
            .find(|task| task.id() == id)
            .ok_or_else(|| DomainError::not_found("Task", id.to_string()))
    }

    fn update_status(&mut self) {
        if !self.tasks.is_empty()
            && self
                .tasks
                .iter()
                .all(|task| task.status() == TaskStatus::Done)
        {
            self.status = ProjectStatus::Completed;
        } else if self.status == ProjectStatus::Completed {
            self.status = if self.tasks.is_empty() {
                ProjectStatus::Open
            } else {
                ProjectStatus::InProgress
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_follows_only_the_current_top_level_tasks() -> DomainResult<()> {
        let mut project = Project::new("Exercise", None)?;
        assert_eq!(project.status(), ProjectStatus::Open);
        assert_eq!(project.progress(), Progress::default());
        let bike = project.add_task("Cycling")?;
        let swim = project.add_task("Swimming")?;
        project.set_task_status(bike, TaskStatus::Done)?;
        assert_eq!(project.progress(), Progress { done: 1, total: 2 });
        assert_eq!(project.status(), ProjectStatus::Open);
        project.set_task_status(swim, TaskStatus::Done)?;
        assert_eq!(project.status(), ProjectStatus::Completed);
        project.set_task_status(bike, TaskStatus::Todo)?;
        assert_eq!(project.status(), ProjectStatus::InProgress);
        project.remove_task(bike)?;
        assert_eq!(project.status(), ProjectStatus::Completed);
        project.remove_task(swim)?;
        assert_eq!(project.status(), ProjectStatus::Open);
        Ok(())
    }

    #[test]
    fn manual_moves_only_change_planning_state() -> DomainResult<()> {
        let mut project = Project::new("Exercise", None)?;
        assert!(project.move_to(ProjectStatus::Completed).is_err());
        project.move_to(ProjectStatus::InProgress)?;
        let task = project.add_task("Run")?;
        assert_eq!(project.status(), ProjectStatus::InProgress);
        project.move_to(ProjectStatus::Open)?;
        assert!(project.move_to(ProjectStatus::Completed).is_err());
        assert_eq!(project.tasks()[0].status(), TaskStatus::Todo);
        project.set_task_status(task, TaskStatus::Done)?;
        project.move_to(ProjectStatus::Completed)?;
        assert!(project.move_to(ProjectStatus::InProgress).is_err());
        assert_eq!(project.status(), ProjectStatus::Completed);
        assert_eq!(project.tasks()[0].status(), TaskStatus::Done);
        Ok(())
    }

    #[test]
    fn subtasks_cannot_have_children_or_cross_parent_boundaries() -> DomainResult<()> {
        let mut project = Project::new("Exercise", None)?;
        let run = project.add_task("Run")?;
        let stretch = project.add_task("Stretch")?;
        let warmup = project.add_subtask(run, "Warm up")?;
        assert!(project.add_subtask(warmup, "Too deep").is_err());
        assert!(
            project
                .set_subtask_status(stretch, warmup, TaskStatus::Done)
                .is_err()
        );
        project.set_task_status(run, TaskStatus::Done)?;
        project.set_task_status(stretch, TaskStatus::Done)?;
        assert_eq!(
            project.tasks()[0].progress(),
            Progress { done: 0, total: 1 }
        );
        assert_eq!(project.status(), ProjectStatus::Completed);
        Ok(())
    }

    #[test]
    fn tracked_minutes_distinguish_absent_zero_and_recorded_time() -> DomainResult<()> {
        let mut project = Project::new("Exercise", None)?;
        let task = project.add_task("Run")?;
        assert_eq!(project.tasks()[0].tracked_minutes(), None);
        for minutes in [Some(0), Some(45), None] {
            project.set_tracked_minutes(task, minutes)?;
            assert_eq!(project.tasks()[0].tracked_minutes(), minutes);
        }
        Ok(())
    }

    #[test]
    fn invalid_titles_leave_work_unchanged() -> DomainResult<()> {
        assert!(Goal::new(" ").is_err());
        assert!(Project::new(&"x".repeat(161), None).is_err());
        let mut project = Project::new("Exercise", None)?;
        let task = project.add_task("  Run  ")?;
        project.set_task_status(task, TaskStatus::Done)?;
        assert!(project.add_task("").is_err());
        assert!(project.add_subtask(task, " ").is_err());
        assert_eq!(project.tasks().len(), 1);
        assert_eq!(project.tasks()[0].title(), "Run");
        assert!(project.tasks()[0].subtasks().is_empty());
        assert_eq!(project.status(), ProjectStatus::Completed);
        Ok(())
    }
}
