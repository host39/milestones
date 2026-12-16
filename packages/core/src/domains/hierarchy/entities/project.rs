use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{
    DomainError, DomainResult, Goal, Presentation, Progress, Schedule, Task, TaskDetails,
    TaskStatus,
};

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
    presentation: Presentation,
    readme: String,
    schedule: Schedule,
    archived: bool,
    status: ProjectStatus,
    tasks: Vec<Task>,
}

impl Project {
    pub fn new(name: &str, goal: Option<&Goal>) -> DomainResult<Self> {
        Ok(Self {
            id: Uuid::now_v7(),
            goal_id: goal.map(Goal::id),
            title: title(name)?,
            presentation: Presentation::default(),
            readme: String::new(),
            schedule: Schedule::default(),
            archived: false,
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

    pub fn presentation(&self) -> &Presentation {
        &self.presentation
    }

    pub fn set_presentation(&mut self, presentation: Presentation) {
        self.presentation = presentation;
    }

    pub fn readme(&self) -> &str {
        &self.readme
    }

    pub fn set_readme(&mut self, readme: String) {
        self.readme = readme;
    }

    pub fn schedule(&self) -> Schedule {
        self.schedule
    }

    pub fn set_schedule(&mut self, schedule: Schedule) {
        self.schedule = schedule;
    }

    pub fn is_archived(&self) -> bool {
        self.archived
    }

    pub fn set_archived(&mut self, archived: bool) {
        self.archived = archived;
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

    pub fn set_task_details(&mut self, id: Uuid, details: TaskDetails) -> DomainResult<()> {
        self.task_mut(id)?.set_details(details);
        Ok(())
    }

    pub fn add_subtask(&mut self, task_id: Uuid, name: &str) -> DomainResult<Uuid> {
        self.task_mut(task_id)?.add_subtask(name)
    }

    pub fn set_subtask_details(
        &mut self,
        task_id: Uuid,
        id: Uuid,
        details: TaskDetails,
    ) -> DomainResult<()> {
        self.task_mut(task_id)?
            .subtask_mut(id)?
            .set_details(details);
        Ok(())
    }

    pub fn set_subtask_status(
        &mut self,
        task_id: Uuid,
        id: Uuid,
        status: TaskStatus,
    ) -> DomainResult<()> {
        self.task_mut(task_id)?.subtask_mut(id)?.set_status(status);
        Ok(())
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

    use jiff::civil::date;

    use crate::{Estimate, Priority};

    #[test]
    fn planning_details_are_independent_at_each_level() -> DomainResult<()> {
        let mut project = Project::new("Race", None)?;
        let task = project.add_task("Training")?;
        let step = project.add_subtask(task, "Warm up")?;
        let other = project.add_task("Check route")?;
        let first = date(2028, 2, 29);
        let last = date(2028, 3, 1);
        let schedule = Schedule::new(Some(first), Some(last))?;
        project.set_schedule(schedule);
        let training = TaskDetails {
            description: "Run 5km".into(),
            priority: Priority::High,
            schedule: Schedule::new(None, Some(last))?,
            estimate: Some(Estimate::new(2.5)?),
            tracked_minutes: Some(30),
        };
        let warmup = TaskDetails {
            description: "Stretch".into(),
            priority: Priority::Low,
            schedule: Schedule::new(Some(first), None)?,
            estimate: Some(Estimate::new(0.5)?),
            tracked_minutes: Some(5),
        };
        project.set_task_details(task, training.clone())?;
        project.set_subtask_details(task, step, warmup.clone())?;
        assert!(
            project
                .set_subtask_details(other, step, TaskDetails::default())
                .is_err()
        );
        assert_eq!(project.schedule(), schedule);
        assert_eq!(project.tasks()[0].details(), &training);
        assert_eq!(project.tasks()[0].subtasks()[0].details(), &warmup);
        assert_eq!(project.tasks()[1].details(), &TaskDetails::default());
        assert_eq!(project.tasks()[1].details().priority, Priority::Medium);
        assert_eq!(project.progress(), Progress { done: 0, total: 2 });

        project.set_schedule(Schedule::default());
        project.set_task_details(task, TaskDetails::default())?;
        assert_eq!(project.schedule().start(), None);
        assert_eq!(project.tasks()[0].details().schedule.end(), None);
        assert_eq!(project.tasks()[0].subtasks()[0].details(), &warmup);
        Ok(())
    }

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
        assert_eq!(project.tasks()[0].details().tracked_minutes, None);
        for minutes in [Some(0), Some(45), None] {
            project.set_task_details(
                task,
                TaskDetails {
                    tracked_minutes: minutes,
                    ..TaskDetails::default()
                },
            )?;
            assert_eq!(project.tasks()[0].details().tracked_minutes, minutes);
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
