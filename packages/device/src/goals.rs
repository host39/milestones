use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Activity, DomainResult, Edit, Goal, GoalFilter, GoalRepository, PaginatedResult,
    PaginationOptions, ProjectHeader, stale, validate_create, validate_save,
};
use uuid::Uuid;

use crate::filter::clauses_match;
use crate::store::{Data, Store, advance, changed, is_live, page, require_current};

impl Data {
    pub fn live_goal(&self, owner: Uuid, id: Uuid) -> Option<&Goal> {
        self.goals
            .get(id)
            .filter(|goal| is_live(goal.record(), owner))
    }

    /// Its projects stay, without a goal.
    fn detach_projects(&mut self, edit: Edit) -> DomainResult<()> {
        let linked: Vec<Uuid> = self
            .projects
            .values()
            .filter(|row| {
                is_live(row.record(), edit.owner) && row.header.goal_id() == Some(edit.id)
            })
            .map(|row| row.id())
            .collect();
        for id in linked {
            self.detach_project(id, edit.actor, edit.at)?;
            self.moves.push(crate::spaces::Move {
                project: id,
                task: false,
                confirmed: false,
            });
        }
        Ok(())
    }

    fn detach_project(&mut self, id: Uuid, actor: Uuid, at: Timestamp) -> DomainResult<()> {
        let Some(row) = self.projects.edit(id) else {
            return Ok(());
        };
        let record = advance(row.header.record(), at)?;
        row.header = ProjectHeader::restore(
            record,
            None,
            row.header.fields().clone(),
            row.header.status(),
        )?;
        self.log(&record, actor, &["goalId"]);
        Ok(())
    }

    /// Apply the usual detach to a project that arrived after its goal was deleted.
    pub fn detach_crossed_projects(&mut self, owner: Uuid) -> DomainResult<bool> {
        let crossed: Vec<_> = self
            .projects
            .iter()
            .filter_map(|(id, row)| {
                if row.id() != id
                    || !is_live(row.record(), owner)
                    || row.record().revision() == i64::MAX
                {
                    return None;
                }
                let goal = row.header.goal_id()?;
                let record = self.goals.get(goal)?.record();
                let deleted_at = record.deleted_at()?;
                (record.owner() == owner && record.id() == goal).then_some((id, deleted_at))
            })
            .collect();
        let changed = !crossed.is_empty();
        for (project, at) in crossed {
            self.detach_project(project, owner, at)?;
        }
        Ok(changed)
    }
}

#[async_trait]
impl GoalRepository for Store {
    async fn create(&self, owner: Uuid, goal: &Goal) -> DomainResult<()> {
        validate_create(owner, goal.record(), "goal")?;
        self.write(|data| {
            data.require_new_id(goal.id())?;
            data.goals.set(goal.id(), goal.clone());
            data.log(
                goal.record(),
                owner,
                &["title", "description", "icon", "color", "order"],
            );
            Ok(())
        })
    }

    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Goal>> {
        Ok(self.read(|data| data.live_goal(owner, id).cloned()))
    }

    async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.read(|data| {
            let record = data.goals.get(id).map(Goal::record);
            data.history(record, owner, "goal", id, options)
        })
    }

    async fn list(
        &self,
        owner: Uuid,
        filter: &GoalFilter,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Goal>> {
        Ok(self.read(|data| {
            let mut goals: Vec<&Goal> = data
                .goals
                .values()
                .filter(|goal| is_live(goal.record(), owner))
                .filter(|goal| {
                    clauses_match(filter.clauses(), |names| {
                        names.iter().any(|name| name == goal.title())
                    })
                })
                .collect();
            goals.sort_by_key(|goal| (goal.order(), goal.id()));
            page(goals, options, Goal::clone)
        }))
    }

    async fn save_checked(
        &self,
        edit: Edit,
        goal: &Goal,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        let record = goal.record();
        validate_save(edit, record, "goal")?;
        self.write(|data| {
            let current = data.goals.get(edit.id).ok_or_else(stale)?.clone();
            require_current(current.record(), edit, record)?;
            if let Some(since) = unchanged_since {
                data.check_creation(edit, "goal", since)?;
            }
            data.goals.set(edit.id, goal.clone());
            if record.is_deleted() {
                data.log_deleted(record, edit.actor);
                data.delete_links(edit, &[edit.id].into())?;
                return data.detach_projects(edit);
            }
            let (old, new) = (current.presentation(), goal.presentation());
            data.log(
                record,
                edit.actor,
                &changed([
                    (current.title() != goal.title(), "title"),
                    (old.description != new.description, "description"),
                    (old.icon != new.icon, "icon"),
                    (old.color != new.color, "color"),
                    (current.order() != goal.order(), "order"),
                ]),
            );
            Ok(())
        })
    }
}
