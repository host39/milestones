mod common;

use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    DependencyScope, DependencyService, DomainResult, Edit, GoalService, PaginationOptions,
    ProjectFields, ProjectPatch, ProjectService, Schedule, TaskDetails, WorkFields, WorkParent,
    WorkScope, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgDependencyRepository, PgGoalRepository, PgProjectRepository, PgWorkRepository,
    SqliteDependencyRepository, SqliteGoalRepository, SqliteProjectRepository,
    SqliteWorkRepository,
};
use sqlx::{PgPool, sqlite::SqlitePoolOptions};
use uuid::Uuid;

use crate::common::{TestResult, owners};

#[tokio::test]
async fn sqlite_dependency_schedule() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
            pool.clone(),
        )))),
    );
    let work = WorkService::new(Arc::new(SqliteWorkRepository::new(pool.clone())));
    let dependencies = DependencyService::new(Arc::new(SqliteDependencyRepository::new(pool)));
    exercise(
        &projects,
        &work,
        &dependencies,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_dependency_schedule(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool.clone())));
    let dependencies = DependencyService::new(Arc::new(PgDependencyRepository::new(pool)));
    exercise(&projects, &work, &dependencies, owner, other).await?;
    Ok(())
}

async fn exercise(
    projects: &ProjectService,
    work: &WorkService,
    dependencies: &DependencyService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let start = date(2028, 2, 29);
    let finish = date(2028, 3, 1);
    let mut ids = Vec::new();
    for (user, schedule) in [
        (owner, Schedule::new(None, Some(finish))?),
        (owner, Schedule::new(None, Some(start))?),
        (owner, Schedule::default()),
        (other, Schedule::new(None, Some(finish))?),
    ] {
        let project = projects
            .create(
                user,
                None,
                Timestamp::UNIX_EPOCH,
                None,
                ProjectFields {
                    title: "Prerequisite".into(),
                    schedule,
                    ..ProjectFields::default()
                },
            )
            .await?;
        let work_parent = WorkParent::Project(project.id());
        let task = work
            .create(
                work_parent,
                Edit {
                    owner: user,
                    id: project.id(),
                    expected_revision: project.record().revision(),
                    at: Timestamp::UNIX_EPOCH,
                },
                None,
                WorkFields {
                    title: "Dependent".into(),
                    details: TaskDetails {
                        schedule: Schedule::new(Some(start), None)?,
                        ..TaskDetails::default()
                    },
                    ..WorkFields::default()
                },
            )
            .await?;
        let edge = dependencies
            .create(
                user,
                DependencyScope::Project(project.id()),
                DependencyScope::Work(WorkScope {
                    parent: work_parent,
                    item_id: task.id(),
                }),
                None,
                Timestamp::UNIX_EPOCH,
            )
            .await?;
        if user == owner && schedule.end() == Some(finish) {
            ids.push(edge.id());
        }
    }
    let task_edge = work_to_project(projects, work, dependencies, owner).await?;
    ids.push(task_edge);
    ids.sort_unstable();
    assert_pages(dependencies, owner, ids).await?;
    project_task_scope(projects, work, dependencies, owner, other).await
}

async fn project_tasks(
    projects: &ProjectService,
    work: &WorkService,
    owner: Uuid,
) -> DomainResult<(Uuid, [DependencyScope; 3])> {
    let at = Timestamp::UNIX_EPOCH;
    let project = projects
        .create(
            owner,
            None,
            at,
            None,
            ProjectFields {
                title: "Roadmap project".into(),
                ..ProjectFields::default()
            },
        )
        .await?;
    let parent = WorkParent::Project(project.id());
    let mut tasks = [DependencyScope::Project(project.id()); 3];
    for (index, scope) in tasks.iter_mut().enumerate() {
        let task = work
            .create(
                parent,
                Edit {
                    owner,
                    at,
                    id: project.id(),
                    expected_revision: project.record().revision() + index as i64,
                },
                None,
                WorkFields {
                    title: format!("Task {index}"),
                    ..WorkFields::default()
                },
            )
            .await?;
        *scope = DependencyScope::Work(WorkScope {
            parent,
            item_id: task.id(),
        });
    }
    Ok((project.id(), tasks))
}

async fn project_task_scope(
    projects: &ProjectService,
    work: &WorkService,
    dependencies: &DependencyService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let (project, [a, b, c]) = project_tasks(projects, work, owner).await?;
    let (neighbor, [outside, next, _]) = project_tasks(projects, work, owner).await?;
    let (private, [foreign, foreign_next, _]) = project_tasks(projects, work, other).await?;
    let at = Timestamp::UNIX_EPOCH;
    let mut expected = vec![
        dependencies.create(owner, a, b, None, at).await?,
        dependencies.create(owner, b, c, None, at).await?,
    ];
    for (owner, blocker, blocked) in [
        (owner, outside, b),
        (owner, outside, next),
        (owner, b, next),
        (owner, DependencyScope::Project(project), b),
        (other, foreign, foreign_next),
    ] {
        dependencies
            .create(owner, blocker, blocked, None, at)
            .await?;
    }
    expected.sort_unstable_by_key(|edge| edge.id());
    for (offset, edge) in (0..).zip(&expected) {
        let page = dependencies
            .project_task_dependencies(owner, project, PaginationOptions { limit: 1, offset })
            .await?;
        assert_eq!(page.total, 2);
        assert_eq!(page.items.as_slice(), std::slice::from_ref(edge));
    }
    archive_project(projects, owner, project).await?;
    let page = PaginationOptions::default();
    assert_eq!(
        dependencies
            .project_task_dependencies(owner, project, page)
            .await?
            .items,
        expected
    );
    assert_eq!(
        dependencies
            .project_task_dependencies(owner, neighbor, page)
            .await?
            .total,
        1
    );
    assert_eq!(
        dependencies
            .project_task_dependencies(owner, private, page)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        dependencies
            .project_task_dependencies(other, project, page)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let removed = &expected[0];
    dependencies
        .delete(Edit {
            owner,
            id: removed.id(),
            expected_revision: removed.record().revision(),
            at,
        })
        .await?;
    let page = dependencies
        .project_task_dependencies(owner, project, page)
        .await?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items.as_slice(), &expected[1..]);
    Ok(())
}

async fn archive_project(
    projects: &ProjectService,
    owner: Uuid,
    project: Uuid,
) -> DomainResult<()> {
    let current = projects.get(owner, project).await?;
    projects
        .update(
            Edit {
                owner,
                id: project,
                expected_revision: current.record().revision(),
                at: Timestamp::UNIX_EPOCH,
            },
            ProjectPatch {
                archived: Some(true),
                ..ProjectPatch::default()
            },
        )
        .await?;
    Ok(())
}

async fn work_to_project(
    projects: &ProjectService,
    work: &WorkService,
    dependencies: &DependencyService,
    owner: Uuid,
) -> DomainResult<Uuid> {
    let start = date(2028, 2, 29);
    let finish = date(2028, 3, 1);
    let project = projects
        .create(
            owner,
            None,
            Timestamp::UNIX_EPOCH,
            None,
            ProjectFields {
                title: "Dependent project".into(),
                schedule: Schedule::new(Some(start), None)?,
                ..ProjectFields::default()
            },
        )
        .await?;
    let parent = WorkParent::Project(project.id());
    let task = work
        .create(
            parent,
            Edit {
                owner,
                id: project.id(),
                expected_revision: project.record().revision(),
                at: Timestamp::UNIX_EPOCH,
            },
            None,
            WorkFields {
                title: "Prerequisite".into(),
                details: TaskDetails {
                    schedule: Schedule::new(None, Some(finish))?,
                    ..TaskDetails::default()
                },
                ..WorkFields::default()
            },
        )
        .await?;
    let edge = dependencies
        .create(
            owner,
            DependencyScope::Work(WorkScope {
                parent,
                item_id: task.id(),
            }),
            DependencyScope::Project(project.id()),
            None,
            Timestamp::UNIX_EPOCH,
        )
        .await?;
    Ok(edge.id())
}

async fn assert_pages(
    dependencies: &DependencyService,
    owner: Uuid,
    expected: Vec<Uuid>,
) -> DomainResult<()> {
    for (offset, id) in (0..).zip(expected) {
        let limit = PaginationOptions { limit: 1, offset };
        let page = dependencies.schedule_warnings(owner, limit).await?;
        assert_eq!(page.total, 2);
        assert_eq!(page.items[0].dependency.id(), id);
        assert_eq!(page.items[0].blocker_finish, date(2028, 3, 1));
        assert_eq!(page.items[0].blocked_start, date(2028, 2, 29));
        assert_eq!(dependencies.schedule_warnings(owner, limit).await?, page);
    }
    let beyond = dependencies
        .schedule_warnings(
            owner,
            PaginationOptions {
                limit: 1,
                offset: 2,
            },
        )
        .await?;
    assert_eq!(beyond.total, 2);
    assert!(beyond.items.is_empty());
    Ok(())
}
