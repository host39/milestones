use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::hierarchy::entities::{title, validate_presentation, validate_text};
use crate::{
    DomainError, DomainResult, Edit, Goal, Presentation, Progress, Record, Schedule, Task,
    TaskDetails, TaskStatus,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ProjectStatus {
    Open,
    InProgress,
    Completed,
}

impl ProjectStatus {
    fn check_move(self, next: Self) -> DomainResult<()> {
        if self != next && (self == Self::Completed || next == Self::Completed) {
            return Err(DomainError::business_rule(
                "Complete all tasks to finish a project, or add or reopen a task to resume it.",
                "PROJECT_COMPLETION",
            ));
        }
        Ok(())
    }

    pub fn after_progress(self, progress: Progress) -> Self {
        match (progress.done, progress.total) {
            (0, 0) if self == Self::Completed => Self::Open,
            (done, total) if total > 0 && done == total => Self::Completed,
            _ if self == Self::Completed => Self::InProgress,
            _ => self,
        }
    }
}

/// Estimated points completed and planned across a project's live top-level tasks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeightedProgress {
    done_points: f64,
    total_points: f64,
}

impl WeightedProgress {
    pub fn new(done_points: f64, total_points: f64) -> DomainResult<Option<Self>> {
        if !total_points.is_finite() || !(0.0..=total_points).contains(&done_points) {
            return Err(DomainError::validation(
                "Invalid estimated progress totals.",
            ));
        }
        Ok(Self {
            done_points,
            total_points,
        }
        .present())
    }

    pub fn done_points(self) -> f64 {
        self.done_points
    }

    pub fn total_points(self) -> f64 {
        self.total_points
    }

    /// The share of estimated points completed, between 0 and 1.
    pub fn fraction(self) -> f64 {
        self.done_points / self.total_points
    }

    fn present(self) -> Option<Self> {
        (self.total_points > 0.0).then_some(self)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProjectFields {
    pub title: String,
    pub presentation: Presentation,
    pub readme: String,
    pub schedule: Schedule,
    pub archived: bool,
}

/// A persisted project can be edited without claiming its tasks have been loaded.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProjectHeader {
    record: Record,
    goal_id: Option<Uuid>,
    fields: ProjectFields,
    status: ProjectStatus,
}

fn live_goal(owner: Uuid, goal: Option<&Goal>) -> DomainResult<Option<Uuid>> {
    if let Some(goal) = goal {
        goal.record().require_live(owner)?;
    }
    Ok(goal.map(Goal::id))
}

impl ProjectHeader {
    pub fn new(record: Record, goal: Option<&Goal>, fields: ProjectFields) -> DomainResult<Self> {
        Self::restore(
            record,
            live_goal(record.owner(), goal)?,
            fields,
            ProjectStatus::Open,
        )
    }

    /// Restore a stored status, including automatic completion, without a manual move.
    pub fn restore(
        record: Record,
        goal_id: Option<Uuid>,
        mut fields: ProjectFields,
        status: ProjectStatus,
    ) -> DomainResult<Self> {
        validate_text("title", &fields.title)?;
        fields.title = title(&fields.title)?;
        validate_presentation(&fields.presentation)?;
        validate_text("readme", &fields.readme)?;
        Ok(Self {
            record,
            goal_id,
            fields,
            status,
        })
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }
    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
    }
    pub fn goal_id(&self) -> Option<Uuid> {
        self.goal_id
    }
    pub fn fields(&self) -> &ProjectFields {
        &self.fields
    }
    pub fn status(&self) -> ProjectStatus {
        self.status
    }

    pub fn update(
        &mut self,
        edit: Edit,
        goal: Option<Option<&Goal>>,
        fields: ProjectFields,
        status: ProjectStatus,
    ) -> DomainResult<()> {
        self.status.check_move(status)?;
        let goal_id = match goal {
            Some(link) => live_goal(self.record.owner(), link)?,
            None => self.goal_id,
        };
        let mut next = Self::restore(self.record, goal_id, fields, status)?;
        next.record = self.record.checked(edit, *self != next)?;
        *self = next;
        Ok(())
    }

    /// The repository must tombstone live descendants in the same transaction.
    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }
}

#[derive(Debug)]
pub struct Project {
    header: ProjectHeader,
    tasks: Vec<Task>,
}

impl Project {
    pub fn new(record: Record, name: &str, goal: Option<&Goal>) -> DomainResult<Self> {
        let fields = ProjectFields {
            title: name.to_owned(),
            ..ProjectFields::default()
        };
        Ok(Self {
            header: ProjectHeader::new(record, goal, fields)?,
            tasks: Vec::new(),
        })
    }

    pub fn id(&self) -> Uuid {
        self.header.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.header.record
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.header
            .record
            .delete(edit, self.tasks.iter_mut().flat_map(Task::records_mut))
    }

    pub fn set_goal(&mut self, edit: Edit, goal: Option<&Goal>) -> DomainResult<()> {
        let goal_id = live_goal(self.header.record.owner(), goal)?;
        self.header
            .record
            .replace(edit, &mut self.header.goal_id, goal_id)
    }

    pub fn goal_id(&self) -> Option<Uuid> {
        self.header.goal_id
    }

    pub fn title(&self) -> &str {
        &self.header.fields.title
    }

    pub fn presentation(&self) -> &Presentation {
        &self.header.fields.presentation
    }

    pub fn set_presentation(&mut self, edit: Edit, presentation: Presentation) -> DomainResult<()> {
        validate_presentation(&presentation)?;
        self.header
            .record
            .replace(edit, &mut self.header.fields.presentation, presentation)
    }

    pub fn readme(&self) -> &str {
        &self.header.fields.readme
    }

    pub fn set_readme(&mut self, edit: Edit, readme: String) -> DomainResult<()> {
        validate_text("readme", &readme)?;
        self.header
            .record
            .replace(edit, &mut self.header.fields.readme, readme)
    }

    pub fn schedule(&self) -> Schedule {
        self.header.fields.schedule
    }

    pub fn set_schedule(&mut self, edit: Edit, schedule: Schedule) -> DomainResult<()> {
        self.header
            .record
            .replace(edit, &mut self.header.fields.schedule, schedule)
    }

    pub fn is_archived(&self) -> bool {
        self.header.fields.archived
    }

    pub fn set_archived(&mut self, edit: Edit, archived: bool) -> DomainResult<()> {
        self.header
            .record
            .replace(edit, &mut self.header.fields.archived, archived)
    }

    pub fn status(&self) -> ProjectStatus {
        self.header.status
    }

    /// Moving a project between planning columns never changes any task.
    pub fn move_to(&mut self, edit: Edit, status: ProjectStatus) -> DomainResult<()> {
        self.header.status.check_move(status)?;
        self.header
            .record
            .replace(edit, &mut self.header.status, status)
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

    pub fn weighted_progress(&self) -> Option<WeightedProgress> {
        let mut progress = WeightedProgress {
            done_points: 0.0,
            total_points: 0.0,
        };
        for task in self.tasks.iter().filter(|task| !task.record().is_deleted()) {
            if let Some(estimate) = task.details().estimate {
                progress.total_points += estimate.points();
                if task.status() == TaskStatus::Done {
                    progress.done_points += estimate.points();
                }
            }
        }
        progress.present()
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
        self.header.record = self.header.record.checked(edit, true)?;
        self.tasks.push(task);
        self.update_status();
        Ok(record.id())
    }

    pub fn remove_task(&mut self, edit: Edit) -> DomainResult<()> {
        let next = self.header.record.related(edit)?;
        self.task_mut(edit.id)?.remove(edit)?;
        self.header.record = next;
        self.update_status();
        Ok(())
    }

    /// Only membership and changes to done/total advance the immediate parent's revision.
    pub fn set_task_status(&mut self, edit: Edit, status: TaskStatus) -> DomainResult<()> {
        let parent = self.header.record;
        let task = self.task_mut(edit.id)?;
        let changes_progress = task.status().changes_progress(status);
        let next = if changes_progress {
            parent.related(edit)?
        } else {
            parent
        };
        task.set_status(edit, status)?;
        self.header.record = next;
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
        self.header.record.require_live(edit.owner)?;
        let record = Record::new(edit.owner, client_id, edit.at)?;
        if let Some(id) = client_id
            && (id == self.id()
                || self.header.goal_id == Some(id)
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
        self.header.status = self.header.status.after_progress(self.progress());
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
    fn header_edits_are_atomic_and_preserve_automatic_completion() -> DomainResult<()> {
        let record = Record::sample();
        let fields = ProjectFields {
            title: "Walk".into(),
            ..Default::default()
        };
        let mut header =
            ProjectHeader::restore(record, None, fields.clone(), ProjectStatus::Completed)?;
        let original = header.clone();
        let edit = record.edit();
        assert!(
            header
                .update(edit, None, fields.clone(), ProjectStatus::Open)
                .is_err()
        );
        let mut invalid = fields.clone();
        invalid.readme = "No\0".into();
        assert!(
            header
                .update(edit, None, invalid, ProjectStatus::Completed)
                .is_err()
        );
        assert_eq!(header, original);

        let goal = Goal::new(Record::sample(), "Fitness")?;
        let fields = ProjectFields {
            title: "  Run  ".into(),
            archived: true,
            ..fields
        };
        header.update(
            edit,
            Some(Some(&goal)),
            fields.clone(),
            ProjectStatus::Completed,
        )?;
        assert_eq!(header.record().revision(), 2);
        assert_eq!(header.goal_id(), Some(goal.id()));
        assert_eq!(header.fields().title, "Run");
        let saved = header.clone();
        header.update(
            header.record().edit(),
            None,
            fields,
            ProjectStatus::Completed,
        )?;
        assert_eq!(header, saved);
        Ok(())
    }

    #[test]
    fn headers_require_live_goals_and_portable_text() -> DomainResult<()> {
        let fields = ProjectFields {
            title: "Run".into(),
            ..Default::default()
        };
        let mut goal = Goal::new(Record::sample(), "Fitness")?;
        let foreign = Record::new(Uuid::from_u128(2), None, Timestamp::UNIX_EPOCH)?;
        assert!(ProjectHeader::new(foreign, Some(&goal), fields.clone()).is_err());
        goal.delete(goal.record().edit())?;
        assert!(ProjectHeader::new(Record::sample(), Some(&goal), fields).is_err());
        for (title, description, icon) in [("A\0", "", ""), ("A", "B\0", ""), ("A", "", "C\0")] {
            let fields = ProjectFields {
                title: title.into(),
                presentation: Presentation {
                    description: description.into(),
                    icon: icon.into(),
                    color: None,
                },
                ..Default::default()
            };
            assert!(ProjectHeader::new(Record::sample(), None, fields).is_err());
        }
        Ok(())
    }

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
        let task = crate::clock::identifier();
        let step = crate::clock::identifier();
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
    fn deletion_respects_the_latest_descendant_time_and_stale_edits_still_fail() -> DomainResult<()>
    {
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
        assert!(
            project
                .delete(Edit {
                    expected_revision: 1,
                    ..parent.edit()
                })
                .is_err()
        );
        assert_eq!(*project.record(), parent);
        project.delete(parent.edit())?;
        assert_eq!(project.record().deleted_at(), Some(later));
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
    fn weighted_progress_uses_positive_estimates_of_live_top_level_tasks() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Race", None)?;
        assert_eq!(project.weighted_progress(), None);
        let unset = project.add_task(project.record().edit(), None, "Check route")?;
        let zero = project.add_task(project.record().edit(), None, "Pack")?;
        let details = |points| -> DomainResult<TaskDetails> {
            Ok(TaskDetails {
                estimate: Some(Estimate::new(points)?),
                ..TaskDetails::default()
            })
        };
        project.set_task_details(project.edit(zero), details(0.0)?)?;
        let step = project.add_subtask(project.edit(unset), None, "Open map")?;
        project.set_subtask_details(unset, project.edit(step), details(30.0)?)?;
        project.set_subtask_status(unset, project.edit(step), TaskStatus::Done)?;
        assert_eq!(project.weighted_progress(), None);

        let done = project.add_task(project.record().edit(), None, "Warm up")?;
        project.set_task_details(project.edit(done), details(1.25)?)?;
        project.set_task_status(project.edit(done), TaskStatus::Done)?;
        let todo = project.add_task(project.record().edit(), None, "Training run")?;
        project.set_task_details(project.edit(todo), details(3.75)?)?;
        let progress = project.weighted_progress().expect("positive estimates");
        assert_eq!(progress.done_points(), 1.25);
        assert_eq!(progress.total_points(), 5.0);
        assert_eq!(progress.fraction(), 0.25);

        project.remove_task(project.edit(todo))?;
        assert_eq!(
            project.weighted_progress(),
            WeightedProgress::new(1.25, 1.25)?
        );
        assert_eq!(project.progress(), Progress { done: 1, total: 3 });
        assert_eq!(project.status(), ProjectStatus::Open);
        Ok(())
    }

    #[test]
    fn weighted_progress_rejects_invalid_totals() -> DomainResult<()> {
        for (done, total) in [
            (-1.0, 1.0),
            (1.0, 0.0),
            (0.0, -1.0),
            (0.0, f64::INFINITY),
            (f64::NAN, 1.0),
            (0.0, f64::NAN),
        ] {
            assert!(WeightedProgress::new(done, total).is_err());
        }
        assert_eq!(WeightedProgress::new(0.0, 0.0)?, None);
        assert_eq!(
            WeightedProgress::new(0.0, 1.25)?.map(WeightedProgress::fraction),
            Some(0.0)
        );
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
