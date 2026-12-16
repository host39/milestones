use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{DomainError, DomainResult, Edit, Presentation, Project, ProjectStatus, Record};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Goal {
    record: Record,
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
    pub fn new(record: Record, name: &str) -> DomainResult<Self> {
        Self::restore(record, name, Presentation::default(), 0)
    }

    /// Rebuild all fields without replaying edits or changing the stored revision.
    pub fn restore(
        record: Record,
        name: &str,
        presentation: Presentation,
        order: u32,
    ) -> DomainResult<Self> {
        validate_text("title", name)?;
        validate_presentation(&presentation)?;
        Ok(Self {
            record,
            title: title(name)?,
            presentation,
            order,
        })
    }

    /// Applying a complete edit produces at most one new revision.
    pub fn update(
        &mut self,
        edit: Edit,
        name: &str,
        presentation: Presentation,
        order: u32,
    ) -> DomainResult<()> {
        let mut next = Self::restore(self.record, name, presentation, order)?;
        next.record = self.record.checked(edit, *self != next)?;
        *self = next;
        Ok(())
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// Detaching linked projects belongs to the enclosing application transaction.
    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn presentation(&self) -> &Presentation {
        &self.presentation
    }

    pub fn set_presentation(&mut self, edit: Edit, presentation: Presentation) -> DomainResult<()> {
        validate_presentation(&presentation)?;
        self.record
            .replace(edit, &mut self.presentation, presentation)
    }

    pub fn order(&self) -> u32 {
        self.order
    }

    pub fn set_order(&mut self, edit: Edit, order: u32) -> DomainResult<()> {
        self.record.replace(edit, &mut self.order, order)
    }

    pub fn counts(&self, projects: &[Project]) -> ProjectCounts {
        let mut counts = ProjectCounts::default();
        if self.record.is_deleted() {
            return counts;
        }
        for project in projects.iter().filter(|p| {
            !p.is_archived()
                && !p.record().is_deleted()
                && p.record().owner() == self.record.owner()
                && p.goal_id() == Some(self.id())
        }) {
            match project.status() {
                ProjectStatus::Open => counts.open += 1,
                ProjectStatus::InProgress => counts.in_progress += 1,
                ProjectStatus::Completed => counts.completed += 1,
            }
        }
        counts
    }
}

fn validate_text(field: &str, text: &str) -> DomainResult<()> {
    if text.contains('\0') {
        return Err(
            DomainError::validation("Remove null characters from the text.").with_field(field),
        );
    }
    Ok(())
}

fn validate_presentation(presentation: &Presentation) -> DomainResult<()> {
    validate_text("description", &presentation.description)?;
    validate_text("icon", &presentation.icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::Timestamp;

    use crate::{Progress, TaskStatus};

    #[test]
    fn full_edits_validate_all_text_before_changing_any_field() -> DomainResult<()> {
        let mut goal = Goal::new(Record::sample(), "Health")?;
        let original = goal.clone();
        for (name, description, icon) in
            [("No\0", "", ""), ("Work", "No\0", ""), ("Work", "", "No\0")]
        {
            let fields = Presentation {
                description: description.into(),
                icon: icon.into(),
                color: None,
            };
            assert!(goal.update(goal.record().edit(), name, fields, 5).is_err());
            assert_eq!(goal, original);
        }
        goal.update(goal.record().edit(), " Work ", Presentation::default(), 5)?;
        assert_eq!(goal.record().revision(), 2);
        assert_eq!(goal.title(), "Work");
        goal.update(goal.record().edit(), "Work", Presentation::default(), 5)?;
        assert_eq!(goal.record().revision(), 2);
        Ok(())
    }

    #[test]
    fn links_require_a_live_goal_with_the_same_owner() -> DomainResult<()> {
        let mut goal = Goal::new(Record::sample(), "Health")?;
        let foreign = Record::new(Uuid::from_u128(2), None, Timestamp::UNIX_EPOCH)?;
        assert!(Project::new(foreign, "Run", Some(&goal)).is_err());
        let mut other = Project::new(foreign, "Run", None)?;
        assert!(other.set_goal(other.record().edit(), Some(&goal)).is_err());
        assert_eq!(other.record(), &foreign);
        let mut project = Project::new(Record::sample(), "Race", Some(&goal))?;
        goal.delete(goal.record().edit())?;
        assert_eq!(
            goal.counts(std::slice::from_ref(&project)),
            ProjectCounts::default()
        );
        project.set_goal(project.record().edit(), None)?;
        assert!(project.goal_id().is_none());
        assert!(
            project
                .set_goal(project.record().edit(), Some(&goal))
                .is_err()
        );
        assert!(goal.set_order(goal.record().edit(), 1).is_err());
        Ok(())
    }

    #[test]
    fn stale_or_regressing_edits_leave_metadata_and_values_unchanged() -> DomainResult<()> {
        let mut goal = Goal::new(Record::sample(), "Health")?;
        let first = goal.record().edit();
        let later = Timestamp::from_second(5).expect("valid second");
        goal.set_order(Edit { at: later, ..first }, 2)?;
        let current = *goal.record();
        assert_eq!(current.revision(), 2);
        assert_eq!(current.updated_at(), later);
        assert_eq!(current.created_at(), first.at);
        assert!(goal.set_order(first, 2).is_err());
        assert!(
            goal.set_order(
                Edit {
                    at: first.at,
                    ..current.edit()
                },
                3
            )
            .is_err()
        );
        assert_eq!(goal.order(), 2);
        assert_eq!(*goal.record(), current);
        Ok(())
    }

    #[test]
    fn goal_and_project_keep_separate_presentations() -> DomainResult<()> {
        let mut goal = Goal::new(Record::sample(), "Health")?;
        goal.set_order(goal.record().edit(), 2)?;
        goal.set_presentation(
            goal.record().edit(),
            Presentation {
                description: "Move **daily**".into(),
                icon: "heart".into(),
                color: Some([15, 118, 110]),
            },
        )?;
        let mut project = Project::new(Record::sample(), "Race", Some(&goal))?;
        project.set_presentation(
            project.record().edit(),
            Presentation {
                description: "Run a 5k".into(),
                icon: "flag".into(),
                color: None,
            },
        )?;
        project.set_readme(project.record().edit(), "# Training plan".into())?;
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
        let goal = Goal::new(Record::sample(), "Health")?;
        let mut project = Project::new(Record::sample(), "Race", Some(&goal))?;
        let task = project.add_task(project.record().edit(), None, "Training")?;
        project.set_archived(project.record().edit(), true)?;
        assert_eq!(
            goal.counts(std::slice::from_ref(&project)),
            ProjectCounts::default()
        );
        project.set_archived(project.record().edit(), false)?;
        assert_eq!(goal.counts(std::slice::from_ref(&project)).open, 1);
        project.set_task_status(project.edit(task), TaskStatus::Done)?;
        project.set_archived(project.record().edit(), true)?;
        assert_eq!(
            goal.counts(std::slice::from_ref(&project)),
            ProjectCounts::default()
        );
        project.set_archived(project.record().edit(), false)?;
        assert_eq!(goal.counts(std::slice::from_ref(&project)).completed, 1);
        assert_eq!(project.progress(), Progress { done: 1, total: 1 });
        Ok(())
    }

    #[test]
    fn health_counts_each_project_once_as_work_changes() -> DomainResult<()> {
        let health = Goal::new(Record::sample(), "Health")?;
        let home = Goal::new(Record::sample(), "Home")?;
        let mut physical = Project::new(Record::sample(), "Physical Health", Some(&health))?;
        let exercise = physical.add_task(physical.record().edit(), None, "Exercise")?;
        let warmup = physical.add_subtask(physical.edit(exercise), None, "Warm up")?;
        physical.set_subtask_status(exercise, physical.edit(warmup), TaskStatus::Done)?;
        assert_eq!(
            physical.tasks()[0].progress(),
            Progress { done: 1, total: 1 }
        );
        assert_eq!(physical.progress(), Progress { done: 0, total: 1 });
        physical.set_task_status(physical.edit(exercise), TaskStatus::Done)?;

        let mut mental = Project::new(Record::sample(), "Mental Health", Some(&health))?;
        mental.move_to(mental.record().edit(), ProjectStatus::InProgress)?;
        let mut projects = [
            physical,
            mental,
            Project::new(Record::sample(), "Sleep", Some(&health))?,
            Project::new(Record::sample(), "Garden", Some(&home))?,
            Project::new(Record::sample(), "Inbox", None)?,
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
        let physical = &mut projects[0];
        physical.add_task(physical.record().edit(), None, "Stretch")?;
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
