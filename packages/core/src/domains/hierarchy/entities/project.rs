use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{
    DomainError, DomainResult, Edit, Goal, Presentation, Progress, Record, Schedule, Task,
    TaskDetails, TaskStatus,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectStatus {
    Open,
    InProgress,
    Completed,
}

#[derive(Debug)]
pub struct Project {
    record: Record,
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
    pub fn new(record: Record, name: &str, goal: Option<&Goal>) -> DomainResult<Self> {
        if let Some(goal) = goal {
            goal.record().require_live(record.owner())?;
        }
        Ok(Self {
            record,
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
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record
            .delete(edit, self.tasks.iter_mut().flat_map(Task::records_mut))
    }

    pub fn set_goal(&mut self, edit: Edit, goal: Option<&Goal>) -> DomainResult<()> {
        if let Some(goal) = goal {
            goal.record().require_live(self.record.owner())?;
        }
        self.record
            .replace(edit, &mut self.goal_id, goal.map(Goal::id))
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

    pub fn set_presentation(&mut self, edit: Edit, presentation: Presentation) -> DomainResult<()> {
        self.record
            .replace(edit, &mut self.presentation, presentation)
    }

    pub fn readme(&self) -> &str {
        &self.readme
    }

    pub fn set_readme(&mut self, edit: Edit, readme: String) -> DomainResult<()> {
        self.record.replace(edit, &mut self.readme, readme)
    }

    pub fn schedule(&self) -> Schedule {
        self.schedule
    }

    pub fn set_schedule(&mut self, edit: Edit, schedule: Schedule) -> DomainResult<()> {
        self.record.replace(edit, &mut self.schedule, schedule)
    }

    pub fn is_archived(&self) -> bool {
        self.archived
    }

    pub fn set_archived(&mut self, edit: Edit, archived: bool) -> DomainResult<()> {
        self.record.replace(edit, &mut self.archived, archived)
    }

    pub fn status(&self) -> ProjectStatus {
        self.status
    }

    /// Moving a project between planning columns never changes any task.
    pub fn move_to(&mut self, edit: Edit, status: ProjectStatus) -> DomainResult<()> {
        if self.status != status
            && (status == ProjectStatus::Completed || self.status == ProjectStatus::Completed)
        {
            return Err(DomainError::business_rule(
                "Complete all tasks to finish a project, or add or reopen a task to resume it.",
                "PROJECT_COMPLETION",
            ));
        }
        self.record.replace(edit, &mut self.status, status)
    }

    /// Includes tombstones for persistence and sync. Progress only counts live work.
    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn progress(&self) -> Progress {
        Progress::count(
            self.tasks
                .iter()
                .filter(|task| !task.record().is_deleted())
                .map(Task::status),
        )
    }

    /// Additions check the parent's revision. Other edits target the child row.
    pub fn add_task(
        &mut self,
        edit: Edit,
        client_id: Option<Uuid>,
        name: &str,
    ) -> DomainResult<Uuid> {
        let record = self.new_child(edit, client_id)?;
        let task = Task::new(record, name)?;
        self.record = self.record.checked(edit, true)?;
        self.tasks.push(task);
        self.update_status();
        Ok(record.id())
    }

    pub fn remove_task(&mut self, edit: Edit) -> DomainResult<()> {
        let next = self.record.related(edit)?;
        self.task_mut(edit.id)?.remove(edit)?;
        self.record = next;
        self.update_status();
        Ok(())
    }

    /// Only membership and changes to done/total advance the immediate parent's revision.
    pub fn set_task_status(&mut self, edit: Edit, status: TaskStatus) -> DomainResult<()> {
        let parent = self.record;
        let task = self.task_mut(edit.id)?;
        let changes_progress = (task.status() == TaskStatus::Done) != (status == TaskStatus::Done);
        let next = if changes_progress {
            parent.related(edit)?
        } else {
            parent
        };
        task.set_status(edit, status)?;
        self.record = next;
        self.update_status();
        Ok(())
    }

    pub fn set_task_details(&mut self, edit: Edit, details: TaskDetails) -> DomainResult<()> {
        self.task_mut(edit.id)?.set_details(edit, details)
    }

    pub fn add_subtask(
        &mut self,
        edit: Edit,
        client_id: Option<Uuid>,
        name: &str,
    ) -> DomainResult<Uuid> {
        let record = self.new_child(edit, client_id)?;
        self.task_mut(edit.id)?.add_subtask(edit, record, name)
    }

    pub fn remove_subtask(&mut self, task_id: Uuid, edit: Edit) -> DomainResult<()> {
        self.task_mut(task_id)?.remove_subtask(edit)
    }

    pub fn set_subtask_details(
        &mut self,
        task_id: Uuid,
        edit: Edit,
        details: TaskDetails,
    ) -> DomainResult<()> {
        self.task_mut(task_id)?
            .subtask_mut(edit.id)?
            .set_details(edit, details)
    }

    pub fn set_subtask_status(
        &mut self,
        task_id: Uuid,
        edit: Edit,
        status: TaskStatus,
    ) -> DomainResult<()> {
        self.task_mut(task_id)?.set_subtask_status(edit, status)
    }

    fn new_child(&self, edit: Edit, client_id: Option<Uuid>) -> DomainResult<Record> {
        self.record.require_live(edit.owner)?;
        let record = Record::new(edit.owner, client_id, edit.at)?;
        if let Some(id) = client_id
            && (id == self.id()
                || self.goal_id == Some(id)
                || self.tasks.iter().any(|task| {
                    task.id() == id || task.subtasks().iter().any(|step| step.id() == id)
                }))
        {
            return Err(
                DomainError::validation("The record ID is already in use.").with_field("id")
            );
        }
        Ok(record)
    }

    fn task_mut(&mut self, id: Uuid) -> DomainResult<&mut Task> {
        self.tasks
            .iter_mut()
            .find(|task| task.id() == id)
            .ok_or_else(|| DomainError::not_found("Task", id.to_string()))
    }

    fn update_status(&mut self) {
        let progress = self.progress();
        if progress.total > 0 && progress.done == progress.total {
            self.status = ProjectStatus::Completed;
        } else if self.status == ProjectStatus::Completed {
            self.status = if progress.total == 0 {
                ProjectStatus::Open
            } else {
                ProjectStatus::InProgress
            };
        }
    }
}

#[cfg(test)]
impl Project {
    pub(crate) fn edit(&self, id: Uuid) -> Edit {
        self.tasks
            .iter()
            .flat_map(|task| {
                std::iter::once(task.record())
                    .chain(task.subtasks().iter().map(|step| step.record()))
            })
            .find(|record| record.id() == id)
            .expect("sample work exists")
            .edit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::Timestamp;
    use jiff::civil::date;

    use crate::{Estimate, Priority};

    #[test]
    fn child_edits_advance_only_the_rows_whose_values_or_progress_change() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Race", None)?;
        let task = project.add_task(project.record().edit(), None, "Training")?;
        let original = *project.record();
        assert_eq!(original.revision(), 2);
        let step = project.add_subtask(project.edit(task), None, "Warm up")?;
        let task_before = *project.tasks()[0].record();
        assert_eq!(task_before.revision(), 2);
        let stale = project.edit(step);
        project.set_subtask_status(task, stale, TaskStatus::Done)?;
        assert_eq!(project.edit(step).expected_revision, 2);
        assert_eq!(project.edit(task).expected_revision, 3);
        assert_eq!(*project.record(), original);
        assert!(
            project
                .set_subtask_status(task, stale, TaskStatus::Todo)
                .is_err()
        );
        project.set_subtask_status(task, project.edit(step), TaskStatus::Done)?;
        assert_eq!(project.edit(step).expected_revision, 2);
        assert_eq!(project.edit(task).expected_revision, 3);
        assert_eq!(
            project.tasks()[0].progress(),
            Progress { done: 1, total: 1 }
        );
        project.set_task_status(project.edit(task), TaskStatus::InProgress)?;
        assert_eq!(*project.record(), original);
        project.set_task_status(project.edit(task), TaskStatus::Done)?;
        let current = *project.record();
        assert_eq!(current.revision(), 3);
        let finished = *project.tasks()[0].record();
        project.set_task_status(finished.edit(), TaskStatus::Done)?;
        project.set_task_details(finished.edit(), TaskDetails::default())?;
        assert_eq!(*project.tasks()[0].record(), finished);
        assert_eq!(*project.record(), current);
        assert!(
            project
                .set_task_status(task_before.edit(), TaskStatus::Todo)
                .is_err()
        );
        assert_eq!(project.status(), ProjectStatus::Completed);
        assert_eq!(*project.record(), current);
        Ok(())
    }

    #[test]
    fn additions_preserve_ids_and_enforce_the_parent_precondition() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Race", None)?;
        let task = Uuid::now_v7();
        let step = Uuid::now_v7();
        let first = project.record().edit();
        assert_eq!(project.add_task(first, Some(task), "Run")?, task);
        assert!(project.add_task(first, None, "Stale").is_err());
        let wrong_owner = Edit {
            owner: Uuid::from_u128(2),
            ..project.edit(task)
        };
        assert!(
            project
                .add_subtask(wrong_owner, Some(step), "Wrong owner")
                .is_err()
        );
        assert!(
            project
                .set_task_status(wrong_owner, TaskStatus::Done)
                .is_err()
        );
        assert_eq!(project.edit(task).expected_revision, 1);
        assert_eq!(
            project.add_subtask(project.edit(task), Some(step), "Stretch")?,
            step
        );
        project.remove_subtask(task, project.edit(step))?;
        assert!(
            project
                .add_task(project.record().edit(), Some(step), "Duplicate")
                .is_err()
        );
        assert_eq!(project.tasks().len(), 1);
        assert_eq!(project.progress(), Progress { done: 0, total: 1 });
        Ok(())
    }

    #[test]
    fn tombstones_survive_cascades_without_counting_as_active_work() -> DomainResult<()> {
        let goal = Goal::new(Record::sample(), "Health")?;
        let mut project = Project::new(Record::sample(), "Race", Some(&goal))?;
        let task = project.add_task(project.record().edit(), None, "Training")?;
        let swim = project.add_task(project.record().edit(), None, "Swim")?;
        let step = project.add_subtask(project.edit(task), None, "Warm up")?;
        let other = project.add_subtask(project.edit(task), None, "Stretch")?;
        project.set_subtask_status(task, project.edit(step), TaskStatus::Done)?;
        project.remove_subtask(task, project.edit(step))?;
        let deleted = *project.tasks()[0].subtasks()[0].record();
        assert!(deleted.is_deleted());
        assert_eq!(
            project.tasks()[0].progress(),
            Progress { done: 0, total: 1 }
        );
        project.set_task_status(project.edit(swim), TaskStatus::Done)?;
        project.remove_task(project.edit(task))?;
        assert_eq!(project.status(), ProjectStatus::Completed);
        assert_eq!(project.progress(), Progress { done: 1, total: 1 });
        assert_eq!(project.tasks()[0].progress(), Progress::default());
        assert!(project.tasks()[0].record().is_deleted());
        assert!(project.tasks()[0].subtasks()[1].record().is_deleted());
        assert!(
            project
                .set_subtask_status(task, project.edit(other), TaskStatus::Done)
                .is_err()
        );
        assert!(
            project
                .add_subtask(project.edit(task), None, "New")
                .is_err()
        );
        project.delete(project.record().edit())?;
        assert!(project.tasks()[1].record().is_deleted());
        assert_eq!(*project.tasks()[0].subtasks()[0].record(), deleted);
        assert_eq!(project.progress(), Progress::default());
        assert_eq!(
            goal.counts(std::slice::from_ref(&project)),
            crate::ProjectCounts::default()
        );
        assert!(
            project
                .set_archived(project.record().edit(), false)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_later_descendant_edit_prevents_partial_deletion() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Race", None)?;
        let task = project.add_task(project.record().edit(), None, "Training")?;
        let step = project.add_subtask(project.edit(task), None, "Warm up")?;
        let later = Timestamp::from_second(5).expect("valid second");
        project.set_subtask_details(
            task,
            Edit {
                at: later,
                ..project.edit(step)
            },
            TaskDetails {
                tracked_minutes: Some(10),
                ..TaskDetails::default()
            },
        )?;
        let parent = *project.record();
        let training = *project.tasks()[0].record();
        assert!(project.delete(parent.edit()).is_err());
        assert!(project.remove_task(training.edit()).is_err());
        assert_eq!(*project.record(), parent);
        assert_eq!(*project.tasks()[0].record(), training);
        project.delete(Edit {
            at: later,
            ..parent.edit()
        })?;
        assert_eq!(project.tasks()[0].record().deleted_at(), Some(later));
        assert_eq!(
            project.tasks()[0].subtasks()[0].record().deleted_at(),
            Some(later)
        );
        Ok(())
    }

    #[test]
    fn planning_details_are_independent_at_each_level() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Race", None)?;
        let task = project.add_task(project.record().edit(), None, "Training")?;
        let step = project.add_subtask(project.edit(task), None, "Warm up")?;
        let other = project.add_task(project.record().edit(), None, "Check route")?;
        let first = date(2028, 2, 29);
        let last = date(2028, 3, 1);
        let schedule = Schedule::new(Some(first), Some(last))?;
        project.set_schedule(project.record().edit(), schedule)?;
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
        project.set_task_details(project.edit(task), training.clone())?;
        project.set_subtask_details(task, project.edit(step), warmup.clone())?;
        assert!(
            project
                .set_subtask_details(other, project.edit(step), TaskDetails::default())
                .is_err()
        );
        assert_eq!(project.schedule(), schedule);
        assert_eq!(project.tasks()[0].details(), &training);
        assert_eq!(project.tasks()[0].subtasks()[0].details(), &warmup);
        assert_eq!(project.tasks()[1].details(), &TaskDetails::default());
        assert_eq!(project.tasks()[1].details().priority, Priority::Medium);
        assert_eq!(project.progress(), Progress { done: 0, total: 2 });

        project.set_schedule(project.record().edit(), Schedule::default())?;
        project.set_task_details(project.edit(task), TaskDetails::default())?;
        assert_eq!(project.schedule().start(), None);
        assert_eq!(project.tasks()[0].details().schedule.end(), None);
        assert_eq!(project.tasks()[0].subtasks()[0].details(), &warmup);
        Ok(())
    }

    #[test]
    fn completion_follows_only_the_current_top_level_tasks() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        assert_eq!(project.status(), ProjectStatus::Open);
        assert_eq!(project.progress(), Progress::default());
        let bike = project.add_task(project.record().edit(), None, "Cycling")?;
        let swim = project.add_task(project.record().edit(), None, "Swimming")?;
        project.set_task_status(project.edit(bike), TaskStatus::Done)?;
        assert_eq!(project.progress(), Progress { done: 1, total: 2 });
        assert_eq!(project.status(), ProjectStatus::Open);
        project.set_task_status(project.edit(swim), TaskStatus::Done)?;
        assert_eq!(project.status(), ProjectStatus::Completed);
        project.set_task_status(project.edit(bike), TaskStatus::Todo)?;
        assert_eq!(project.status(), ProjectStatus::InProgress);
        project.remove_task(project.edit(bike))?;
        assert_eq!(project.status(), ProjectStatus::Completed);
        project.remove_task(project.edit(swim))?;
        assert_eq!(project.status(), ProjectStatus::Open);
        Ok(())
    }

    #[test]
    fn manual_moves_only_change_planning_state() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        assert!(
            project
                .move_to(project.record().edit(), ProjectStatus::Completed)
                .is_err()
        );
        project.move_to(project.record().edit(), ProjectStatus::InProgress)?;
        let task = project.add_task(project.record().edit(), None, "Run")?;
        assert_eq!(project.status(), ProjectStatus::InProgress);
        project.move_to(project.record().edit(), ProjectStatus::Open)?;
        assert!(
            project
                .move_to(project.record().edit(), ProjectStatus::Completed)
                .is_err()
        );
        assert_eq!(project.tasks()[0].status(), TaskStatus::Todo);
        project.set_task_status(project.edit(task), TaskStatus::Done)?;
        project.move_to(project.record().edit(), ProjectStatus::Completed)?;
        assert!(
            project
                .move_to(project.record().edit(), ProjectStatus::InProgress)
                .is_err()
        );
        assert_eq!(project.status(), ProjectStatus::Completed);
        assert_eq!(project.tasks()[0].status(), TaskStatus::Done);
        Ok(())
    }

    #[test]
    fn subtasks_cannot_have_children_or_cross_parent_boundaries() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        let run = project.add_task(project.record().edit(), None, "Run")?;
        let stretch = project.add_task(project.record().edit(), None, "Stretch")?;
        let warmup = project.add_subtask(project.edit(run), None, "Warm up")?;
        assert!(
            project
                .add_subtask(project.edit(warmup), None, "Too deep")
                .is_err()
        );
        assert!(
            project
                .set_subtask_status(stretch, project.edit(warmup), TaskStatus::Done)
                .is_err()
        );
        project.set_task_status(project.edit(run), TaskStatus::Done)?;
        project.set_task_status(project.edit(stretch), TaskStatus::Done)?;
        assert_eq!(
            project.tasks()[0].progress(),
            Progress { done: 0, total: 1 }
        );
        assert_eq!(project.status(), ProjectStatus::Completed);
        Ok(())
    }

    #[test]
    fn tracked_minutes_distinguish_absent_zero_and_recorded_time() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        let task = project.add_task(project.record().edit(), None, "Run")?;
        assert_eq!(project.tasks()[0].details().tracked_minutes, None);
        for minutes in [Some(0), Some(45), None] {
            project.set_task_details(
                project.edit(task),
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
        assert!(Goal::new(Record::sample(), " ").is_err());
        assert!(Project::new(Record::sample(), &"x".repeat(161), None).is_err());
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        let task = project.add_task(project.record().edit(), None, "  Run  ")?;
        project.set_task_status(project.edit(task), TaskStatus::Done)?;
        assert!(project.add_task(project.record().edit(), None, "").is_err());
        assert!(project.add_subtask(project.edit(task), None, " ").is_err());
        assert_eq!(project.tasks().len(), 1);
        assert_eq!(project.tasks()[0].title(), "Run");
        assert!(project.tasks()[0].subtasks().is_empty());
        assert_eq!(project.status(), ProjectStatus::Completed);
        Ok(())
    }
}
