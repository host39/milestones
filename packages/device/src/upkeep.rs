//! What the server does every day for accounts it can read. A device does it when it opens.

use std::collections::HashSet;

use jiff::Timestamp;
use jiff::ToSpan;
use jiff::civil::Date;
use milestones_core::{DomainResult, Edit, TaskStatus};
use uuid::Uuid;

use crate::rows::Totals;
use crate::store::{Data, Store, is_live, today};

impl Data {
    /// Continues iteration calendars that have a schedule, once their last cycle began.
    fn continue_iterations(
        &mut self,
        owner: Uuid,
        at: Timestamp,
        today: Date,
        paused: &HashSet<Uuid>,
    ) -> DomainResult<()> {
        let due: Vec<_> = self
            .fields
            .values()
            .filter(|row| is_live(row.record(), owner))
            .filter(|row| !paused.contains(&row.field.project_id()))
            .filter(|row| {
                self.live_project(owner, row.field.project_id())
                    .is_some_and(|project| !project.header.fields().archived)
            })
            .filter_map(|row| {
                let last = row
                    .iterations
                    .last()
                    .filter(|last| last.first_date <= today)?;
                let batch = row.schedule?.upcoming(last.last_date, today)?;
                let edit = Edit {
                    owner,
                    actor: owner,
                    id: row.field.id(),
                    expected_revision: row.record().revision(),
                    at,
                };
                Some((row.field.project_id(), edit, batch))
            })
            .collect();
        for (project, edit, batch) in due {
            self.append_iterations(project, edit, batch)?;
        }
        Ok(())
    }

    /// One sample a day for every project, kept for a year.
    fn sample_progress(&mut self, owner: Uuid, today: Date, paused: &HashSet<Uuid>) {
        let day = today.to_string();
        let first = today.saturating_sub(365.days()).to_string();
        let missing: Vec<Uuid> = self
            .projects
            .values()
            .filter(|row| is_live(row.record(), owner) && !row.samples.contains_key(&day))
            .filter(|row| !paused.contains(&row.id()))
            .map(|row| row.id())
            .collect();
        for project in missing {
            let mut totals = Totals { done: 0, total: 0 };
            for task in self.tasks_of(project) {
                totals.total += 1;
                totals.done += u64::from(task.item.status() == TaskStatus::Done);
            }
            if let Some(row) = self.projects.edit(project) {
                row.samples.insert(day.clone(), totals);
                row.samples = row.samples.split_off(&first);
            }
        }
    }
}

impl Store {
    /// Skip projects awaiting a sharing update before making any local changes.
    pub fn catch_up(
        &self,
        owner: Uuid,
        now: Timestamp,
        paused: &HashSet<Uuid>,
    ) -> DomainResult<()> {
        // Records keep microseconds.
        let at = Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now);
        let today = today();
        self.write(|data| {
            data.continue_iterations(owner, at, today, paused)?;
            data.sample_progress(owner, today, paused);
            Ok(())
        })
    }
}
