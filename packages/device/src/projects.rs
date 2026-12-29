use std::collections::BTreeMap;

use async_trait::async_trait;
use jiff::{Timestamp, ToSpan};
use milestones_core::Shared;
use milestones_core::{
    Activity, CopyPlan, DomainError, DomainResult, Edit, PaginatedResult, PaginationOptions,
    ProjectCounts, ProjectFilter, ProjectHeader, ProjectPredicate, ProjectProgress,
    ProjectProgressSample, ProjectRepository, ProjectScope, ProjectStatus, ProjectView, TaskStatus,
    ViewLayout, WeightedProgress, stale, validate_create, validate_save,
};
use uuid::Uuid;

use crate::filter::{clauses_match, date_matches, name_matches};
use crate::rows::{ProjectRow, ViewRow, WorkRow};
use crate::spaces::Move;
use crate::store::{Data, Store, changed, is_live, page, require_current, today};

fn not_found(id: Uuid) -> DomainError {
    DomainError::not_found("Project", id.to_string())
}

mod copy;

impl Data {
    fn insert_project(
        &mut self,
        project: &ProjectHeader,
        assistant_excluded: bool,
    ) -> DomainResult<()> {
        let owner = project.record().owner();
        self.require_goal(owner, project.goal_id())?;
        // Hosted create and copy have no confirmation for inherited sharing. Refuse
        // before staging even the first record of a copy.
        if self.hosted
            && project
                .goal_id()
                .is_some_and(|id| self.space_of(owner, Shared::Goal(id)).is_some())
        {
            return Err(DomainError::business_rule(
                "Use the Milestones app to create or copy a project into a shared goal.",
                "SHARING_UNAVAILABLE",
            ));
        }
        self.require_new_id(project.id())?;
        self.projects.set(
            project.id(),
            ProjectRow {
                header: project.clone(),
                assistant_excluded,
                samples: BTreeMap::new(),
            },
        );
        self.log(
            project.record(),
            owner,
            &[
                "goalId",
                "title",
                "description",
                "readme",
                "icon",
                "color",
                "archived",
                "status",
                "start",
                "end",
            ],
        );
        Ok(())
    }

    pub fn live_project(&self, owner: Uuid, id: Uuid) -> Option<&ProjectRow> {
        self.projects
            .get(id)
            .filter(|row| is_live(row.record(), owner))
    }

    pub fn require_project(&self, owner: Uuid, id: Uuid) -> DomainResult<&ProjectRow> {
        self.live_project(owner, id).ok_or_else(|| not_found(id))
    }

    /// Live tasks of a project, without their subtasks, in ID order.
    pub fn tasks_of(&self, project: Uuid) -> impl Iterator<Item = &WorkRow> {
        self.work
            .values()
            .filter(move |row| row.is_live() && row.is_task() && row.parent.project_id() == project)
    }

    fn require_goal(&self, owner: Uuid, id: Option<Uuid>) -> DomainResult<()> {
        match id {
            Some(id) if self.live_goal(owner, id).is_none() => {
                Err(DomainError::not_found("Goal", id.to_string()))
            }
            _ => Ok(()),
        }
    }

    fn project_matches(&self, header: &ProjectHeader, filter: &ProjectFilter) -> bool {
        let owner = header.record().owner();
        clauses_match(filter.clauses(), |predicate| match predicate {
            ProjectPredicate::Goal(test) => {
                let goal = header.goal_id().and_then(|id| self.live_goal(owner, id));
                name_matches(test, goal.map(|goal| goal.title()))
            }
            ProjectPredicate::Status(status) => header.status() == *status,
            ProjectPredicate::Start(test) => date_matches(*test, header.fields().schedule.start()),
            ProjectPredicate::Due(test) => date_matches(*test, header.fields().schedule.end()),
        })
    }

    fn progress_of(&self, account: Uuid) -> Vec<ProjectProgress> {
        let mut projects: BTreeMap<Uuid, ProjectProgress> = self
            .projects
            .values()
            .filter(|row| {
                !row.header.fields().archived
                    && self.role(account, Shared::Project(row.id())).is_some()
            })
            .map(|row| {
                let id = row.id();
                let empty = ProjectProgress {
                    id,
                    done: 0,
                    total: 0,
                    overdue: 0,
                };
                (id, empty)
            })
            .collect();
        let today = today();
        for row in self
            .work
            .values()
            .filter(|row| row.is_live() && row.is_task())
        {
            let Some(progress) = projects.get_mut(&row.parent.project_id()) else {
                continue;
            };
            let done = row.item.status() == TaskStatus::Done;
            let due = row.item.fields().details.schedule.end();
            progress.total += 1;
            progress.done += u64::from(done);
            progress.overdue += u64::from(!done && due.is_some_and(|due| due < today));
        }
        projects.into_values().collect()
    }
}

impl Store {
    pub fn assistant_projects(&self, owner: Uuid) -> Vec<Uuid> {
        self.project_ids(owner, true)
    }

    pub fn owned_projects(&self, owner: Uuid) -> Vec<Uuid> {
        self.project_ids(owner, false)
    }

    fn project_ids(&self, owner: Uuid, assistant: bool) -> Vec<Uuid> {
        self.read(|data| {
            let rows = data.projects.values();
            let rows = rows.filter(|row| {
                is_live(row.record(), owner) && (!assistant || !row.assistant_excluded)
            });
            let mut ids: Vec<Uuid> = rows.map(|row| row.record().id()).collect();
            ids.sort_unstable();
            ids
        })
    }
}

#[async_trait]
impl ProjectRepository for Store {
    async fn copy(&self, plan: &CopyPlan) -> DomainResult<()> {
        self.write(|data| data.copy_project(plan))
    }

    async fn create(
        &self,
        owner: Uuid,
        project: &ProjectHeader,
        first: ViewLayout,
    ) -> DomainResult<()> {
        validate_create(owner, project.record(), "project")?;
        if project.status() != ProjectStatus::Open {
            return Err(DomainError::validation("A new project must be open."));
        }
        self.write(|data| {
            data.insert_project(project, false)?;
            for view in ProjectView::defaults(project, first)? {
                let limits = Vec::new();
                data.views.set(view.id(), ViewRow { view, limits });
            }
            Ok(())
        })
    }

    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<ProjectHeader>> {
        Ok(self.read(|data| data.live_project(owner, id).map(|row| row.header.clone())))
    }

    async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.read(|data| {
            let record = data.projects.get(id).map(ProjectRow::record);
            data.history(record, owner, "project", id, options)
        })
    }

    async fn list(
        &self,
        owner: Uuid,
        scope: ProjectScope,
        archived: bool,
        filter: &ProjectFilter,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectHeader>> {
        Ok(self.read(|data| {
            let projects = data
                .projects
                .values()
                .map(|row| &row.header)
                .filter(|header| {
                    is_live(header.record(), owner) && header.fields().archived == archived
                })
                .filter(|header| match (&scope, header.goal_id()) {
                    (ProjectScope::All, _) => true,
                    (ProjectScope::Projects(ids), _) => ids.contains(&header.id()),
                    (ProjectScope::Unassigned, goal) => goal.is_none(),
                    (ProjectScope::Goal(id), goal) => goal == Some(*id),
                    (ProjectScope::Goals(ids), Some(goal)) => {
                        ids.contains(&goal) && data.live_goal(owner, goal).is_some()
                    }
                    (ProjectScope::Goals(_), None) => false,
                })
                .filter(|header| data.project_matches(header, filter))
                .collect();
            page(projects, options, ProjectHeader::clone)
        }))
    }

    async fn counts(
        &self,
        owner: Uuid,
        goal_id: Uuid,
        assistant: bool,
    ) -> DomainResult<ProjectCounts> {
        self.read(|data| {
            data.require_goal(owner, Some(goal_id))?;
            let mut counts = ProjectCounts::default();
            for row in data.projects.values().filter(|row| {
                is_live(row.record(), owner)
                    && row.header.goal_id() == Some(goal_id)
                    && !row.header.fields().archived
                    && !(assistant && row.assistant_excluded)
            }) {
                match row.header.status() {
                    ProjectStatus::Open => counts.open += 1,
                    ProjectStatus::InProgress => counts.in_progress += 1,
                    ProjectStatus::Completed => counts.completed += 1,
                }
            }
            Ok(counts)
        })
    }

    async fn assistant_excluded(&self, owner: Uuid, project: Uuid) -> DomainResult<Option<bool>> {
        Ok(self.read(|data| {
            data.live_project(owner, project)
                .map(|row| row.assistant_excluded)
        }))
    }

    async fn set_assistant_excluded(
        &self,
        owner: Uuid,
        project: Uuid,
        excluded: bool,
    ) -> DomainResult<Option<bool>> {
        self.write(|data| {
            if data.live_project(owner, project).is_none() {
                return Ok(None);
            }
            Ok(data.projects.edit(project).map(|row| {
                row.assistant_excluded = excluded;
                excluded
            }))
        })
    }

    async fn list_progress(
        &self,
        account: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectProgress>> {
        Ok(self.read(|data| page(data.progress_of(account), options, |progress| progress)))
    }

    async fn progress_history(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Option<Vec<ProjectProgressSample>>> {
        let today = today();
        let first = today.saturating_sub(365.days()).to_string();
        let last = today.to_string();
        Ok(self.read(|data| {
            let row = data.live_project(owner, project)?;
            Some(
                row.samples
                    .range(first..=last)
                    .map(|(day, totals)| ProjectProgressSample {
                        day: day.clone(),
                        done: totals.done,
                        total: totals.total,
                    })
                    .collect(),
            )
        }))
    }

    async fn weighted_progress(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<WeightedProgress>> {
        self.read(|data| {
            data.require_project(owner, id)?;
            let (mut done, mut total) = (0.0, 0.0);
            for row in data.tasks_of(id) {
                if let Some(estimate) = row.item.fields().details.estimate {
                    total += estimate.points();
                    if row.item.status() == TaskStatus::Done {
                        done += estimate.points();
                    }
                }
            }
            WeightedProgress::new(done, total)
        })
    }

    async fn save_checked(
        &self,
        edit: Edit,
        previous_goal_id: Option<Uuid>,
        project: &ProjectHeader,
        confirm_sharing: bool,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        let record = project.record();
        validate_save(edit, record, "project")?;
        self.write(|data| {
            data.require_goal(edit.owner, previous_goal_id)
                .map_err(|_| stale())?;
            data.require_goal(edit.owner, project.goal_id())?;
            if !confirm_sharing
                && let Some(goal) = project
                    .goal_id()
                    .filter(|goal| Some(*goal) != previous_goal_id)
            {
                data.confirm_audience(edit.id, Shared::Goal(goal))?;
            }
            if let Some(since) = unchanged_since {
                data.check_creation(edit, "project", since)?;
            }
            let deletion = record
                .is_deleted()
                .then(|| data.after_work(edit, |row| row.parent.project_id() == edit.id));
            let row = data.projects.edit(edit.id).ok_or_else(stale)?;
            let current = std::mem::replace(&mut row.header, project.clone());
            require_current(current.record(), edit, record)?;
            let completed = |header: &ProjectHeader| header.status() == ProjectStatus::Completed;
            if current.goal_id() != previous_goal_id || completed(&current) != completed(project) {
                return Err(stale());
            }
            if let Some(edit) = deletion {
                row.header = current;
                row.header.delete(edit)?;
                let deleted = *row.header.record();
                data.log_deleted(&deleted, edit.actor);
                return data.delete_project_content(edit);
            }
            let (old, new) = (current.fields(), project.fields());
            let (look, next) = (&old.presentation, &new.presentation);
            data.log(
                record,
                edit.actor,
                &changed([
                    (current.goal_id() != project.goal_id(), "goalId"),
                    (old.title != new.title, "title"),
                    (look.description != next.description, "description"),
                    (old.readme != new.readme, "readme"),
                    (look.icon != next.icon, "icon"),
                    (look.color != next.color, "color"),
                    (old.archived != new.archived, "archived"),
                    (current.status() != project.status(), "status"),
                    (old.schedule.start() != new.schedule.start(), "start"),
                    (old.schedule.end() != new.schedule.end(), "end"),
                ]),
            );
            if current.goal_id() != project.goal_id() {
                data.moves.push(Move::Project {
                    project: edit.id,
                    previous: current.goal_id(),
                    destination: project.goal_id(),
                    confirmed: confirm_sharing,
                });
            }
            Ok(())
        })
    }
}
