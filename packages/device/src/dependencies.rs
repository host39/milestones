use std::collections::BTreeSet;

use async_trait::async_trait;
use jiff::civil::Date;
use milestones_core::{
    Dependency, DependencyId, DependencyRepository, DependencyScheduleWarning, DependencyScope,
    DomainError, DomainResult, Edit, PaginatedResult, PaginationOptions, ProjectStatus, Record,
    TaskStatus, WorkScope, validate_create,
};
use uuid::Uuid;

use crate::store::{Data, Store, is_live, page};

fn missing(id: Uuid) -> DomainError {
    DomainError::not_found("Dependency", id.to_string())
}

impl Data {
    fn is_live_endpoint(&self, owner: Uuid, endpoint: DependencyId) -> bool {
        match endpoint {
            DependencyId::Project(id) => self.live_project(owner, id).is_some(),
            DependencyId::Task(id) | DependencyId::Subtask(id) => self
                .work
                .get(id)
                .is_some_and(|row| is_live(row.record(), owner)),
        }
    }

    /// Live edges between live records, in ID order.
    pub(crate) fn edges(&self, owner: Uuid) -> impl Iterator<Item = &Dependency> {
        self.dependencies.values().filter(move |edge| {
            is_live(edge.record(), owner)
                && self.is_live_endpoint(owner, edge.blocker())
                && self.is_live_endpoint(owner, edge.blocked())
        })
    }

    /// The caller also filters the target tasks by project. Never infer a blocker from a
    /// project this connection cannot read, even when the blocked task itself is visible.
    pub(crate) fn blocked_tasks(&self, owner: Uuid, projects: &BTreeSet<Uuid>) -> BTreeSet<Uuid> {
        self.edges(owner)
            .filter_map(|edge| {
                let DependencyId::Task(task) = edge.blocked() else {
                    return None;
                };
                let project = self.endpoint_project(edge.blocker())?;
                if !projects.contains(&project) {
                    return None;
                }
                let header = &self.live_project(owner, project)?.header;
                if header.fields().archived {
                    return None;
                }
                let unfinished = match edge.blocker() {
                    DependencyId::Project(_) => header.status() != ProjectStatus::Completed,
                    DependencyId::Task(id) | DependencyId::Subtask(id) => {
                        let parent = self.work.get(id)?.parent;
                        let row = self.live_work(
                            owner,
                            WorkScope {
                                parent,
                                item_id: id,
                            },
                        )?;
                        row.item.status() != TaskStatus::Done
                    }
                };
                unfinished.then_some(task)
            })
            .collect()
    }

    fn require_endpoints(&self, owner: Uuid, endpoints: [DependencyScope; 2]) -> DomainResult<()> {
        for endpoint in endpoints {
            self.require_project(owner, endpoint.project_id())?;
            if let DependencyScope::Work(work) = endpoint
                && self.live_work(owner, work).is_none()
            {
                return Err(DomainError::not_found(
                    "Work item",
                    work.item_id.to_string(),
                ));
            }
        }
        Ok(())
    }

    fn dates(&self, endpoint: DependencyId) -> (Option<Date>, Option<Date>) {
        let schedule = match endpoint {
            DependencyId::Project(id) => self
                .projects
                .get(id)
                .map(|row| row.header.fields().schedule),
            DependencyId::Task(id) | DependencyId::Subtask(id) => self
                .work
                .get(id)
                .map(|row| row.item.fields().details.schedule),
        }
        .unwrap_or_default();
        (schedule.start(), schedule.end())
    }

    fn warning(&self, edge: &Dependency) -> Option<DependencyScheduleWarning> {
        if matches!(edge.blocked(), DependencyId::Subtask(_)) {
            return None;
        }
        let (_, finish) = self.dates(edge.blocker());
        let (start, _) = self.dates(edge.blocked());
        DependencyScheduleWarning::new(edge.clone(), finish, start)
    }

    fn endpoint_project(&self, endpoint: DependencyId) -> Option<Uuid> {
        match endpoint {
            DependencyId::Project(id) => Some(id),
            DependencyId::Task(id) | DependencyId::Subtask(id) => {
                self.work.get(id).map(|row| row.parent.project_id())
            }
        }
    }

    fn is_task_of(&self, project: Uuid, endpoint: DependencyId) -> bool {
        match endpoint {
            DependencyId::Task(id) => self
                .work
                .get(id)
                .is_some_and(|row| row.parent.project_id() == project),
            _ => false,
        }
    }
}

#[async_trait]
impl DependencyRepository for Store {
    async fn create(
        &self,
        owner: Uuid,
        record: Record,
        blocker: DependencyScope,
        blocked: DependencyScope,
    ) -> DomainResult<Dependency> {
        validate_create(owner, &record, "dependency")?;
        self.write(|data| {
            data.require_endpoints(owner, [blocker, blocked])?;
            data.require_new_id(record.id())?;
            let graph: Vec<Dependency> = data.edges(owner).cloned().collect();
            let edge = Dependency::link(record, blocker.target(), blocked.target(), &graph)?;
            data.dependencies.set(edge.id(), edge.clone());
            Ok(edge)
        })
    }

    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Dependency>> {
        Ok(self.read(|data| data.edges(owner).find(|edge| edge.id() == id).cloned()))
    }

    async fn list(
        &self,
        owner: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Dependency>> {
        Ok(self.read(|data| page(data.edges(owner).collect(), options, Dependency::clone)))
    }

    async fn project_task_dependencies(
        &self,
        owner: Uuid,
        project: Uuid,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Dependency>> {
        self.read(|data| {
            data.require_project(owner, project)?;
            let edges = data
                .edges(owner)
                .filter(|edge| {
                    data.is_task_of(project, edge.blocker())
                        && data.is_task_of(project, edge.blocked())
                })
                .collect();
            Ok(page(edges, options, Dependency::clone))
        })
    }

    async fn schedule_warnings(
        &self,
        owner: Uuid,
        projects: Option<&[Uuid]>,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<DependencyScheduleWarning>> {
        Ok(self.read(|data| {
            let warnings = data
                .edges(owner)
                .filter(|edge| {
                    projects.is_none_or(|projects| {
                        [edge.blocker(), edge.blocked()]
                            .into_iter()
                            .all(|endpoint| {
                                data.endpoint_project(endpoint)
                                    .is_some_and(|id| projects.contains(&id))
                            })
                    })
                })
                .filter_map(|edge| data.warning(edge))
                .collect();
            page(warnings, options, |warning| warning)
        }))
    }

    async fn update(
        &self,
        edit: Edit,
        blocker: DependencyScope,
        blocked: DependencyScope,
    ) -> DomainResult<Dependency> {
        self.write(|data| {
            data.require_endpoints(edit.owner, [blocker, blocked])?;
            let mut graph: Vec<Dependency> = data.edges(edit.owner).cloned().collect();
            let index = graph
                .iter()
                .position(|edge| edge.id() == edit.id)
                .ok_or_else(|| missing(edit.id))?;
            let mut edge = graph.swap_remove(index);
            edge.retarget(edit, blocker.target(), blocked.target(), &graph)?;
            if edge.record().revision() != edit.expected_revision {
                data.dependencies.set(edge.id(), edge.clone());
            }
            Ok(edge)
        })
    }

    async fn delete(&self, edit: Edit) -> DomainResult<()> {
        self.write(|data| {
            let mut edge = data
                .edges(edit.owner)
                .find(|edge| edge.id() == edit.id)
                .ok_or_else(|| missing(edit.id))?
                .clone();
            edge.delete(edit)?;
            data.dependencies.set(edge.id(), edge);
            Ok(())
        })
    }
}
