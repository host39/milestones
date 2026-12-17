mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, GoalService, PaginationOptions, Presentation, ProjectFields, ProjectPatch,
    ProjectScope, ProjectService, Record, WorkFields, WorkHeader, WorkParent, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgGoalRepository, PgProjectRepository, PgWorkRepository, SqliteGoalRepository,
    SqliteProjectRepository, SqliteWorkRepository,
};
use sqlx::{PgPool, sqlite::SqlitePoolOptions};
use uuid::Uuid;

use crate::common::{TestResult, owners};

#[tokio::test]
async fn sqlite_planning_scope() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let goals = Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
        pool.clone(),
    ))));
    let projects = ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        goals.clone(),
    );
    let work = WorkService::new(Arc::new(SqliteWorkRepository::new(pool)));
    exercise(
        &goals,
        &projects,
        &work,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_planning_scope(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let goals = Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
        pool.clone(),
    ))));
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        goals.clone(),
    );
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool)));
    exercise(&goals, &projects, &work, owner, other).await?;
    Ok(())
}

fn at(time: i64) -> Timestamp {
    Timestamp::from_microsecond(time).expect("fixture time")
}

fn edit(record: &Record, time: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(time),
    }
}

async fn make_project(
    projects: &ProjectService,
    work: &WorkService,
    owner: Uuid,
    goal: Uuid,
) -> DomainResult<(WorkParent, WorkHeader)> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            Some(goal),
            ProjectFields {
                title: "Project".into(),
                ..Default::default()
            },
        )
        .await?;
    let parent = WorkParent::Project(project.id());
    let task = work
        .create(
            parent,
            edit(project.record(), 1),
            None,
            WorkFields {
                title: "Task".into(),
                ..Default::default()
            },
        )
        .await?;
    Ok((parent, task))
}

async fn exercise(
    goals: &GoalService,
    projects: &ProjectService,
    work: &WorkService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let goal = goals
        .create(owner, None, at(0), "Plans", Presentation::default(), 0)
        .await?;
    let private_goal = goals
        .create(other, None, at(0), "Private", Presentation::default(), 0)
        .await?;
    let (first, task) = make_project(projects, work, owner, goal.id()).await?;
    let (second, _) = make_project(projects, work, owner, goal.id()).await?;
    let (archived, _) = make_project(projects, work, owner, goal.id()).await?;
    let (deleted, _) = make_project(projects, work, owner, goal.id()).await?;
    let (private, _) = make_project(projects, work, other, private_goal.id()).await?;

    let parent = WorkParent::Task {
        project_id: first.project_id(),
        task_id: task.id(),
    };
    let leaf = work
        .create(
            parent,
            edit(task.record(), 2),
            None,
            WorkFields {
                title: "Leaf".into(),
                ..Default::default()
            },
        )
        .await?;
    let current = projects.get(owner, archived.project_id()).await?;
    projects
        .update(
            edit(current.record(), 3),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    let current = projects.get(owner, deleted.project_id()).await?;
    projects.delete(edit(current.record(), 3)).await?;

    let result = work
        .planning_tasks(
            owner,
            &[first.project_id(), private.project_id()],
            &[goal.id(), private_goal.id()],
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(result.total, 3);
    let ids: Vec<_> = result.items.iter().map(|(_, item)| item.id()).collect();
    let position = ids
        .iter()
        .position(|&id| id == task.id())
        .expect("task is visible");
    assert_eq!(result.items[position].0, first);
    let (nested, item) = &result.items[position + 1];
    assert_eq!((*nested, item.id()), (parent, leaf.id()));
    let single = work
        .planning_tasks(
            owner,
            &[second.project_id()],
            &[],
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(single.total, 1);
    assert_eq!(single.items[0].0, second);
    assert_paging(work, owner, goal.id(), &ids).await?;
    assert_project_selection(
        goals,
        projects,
        owner,
        goal.id(),
        private_goal.id(),
        [first.project_id(), second.project_id()],
        archived.project_id(),
    )
    .await
}

async fn assert_paging(
    work: &WorkService,
    owner: Uuid,
    goal: Uuid,
    ids: &[Uuid],
) -> DomainResult<()> {
    let page = work
        .planning_tasks(
            owner,
            &[],
            &[goal],
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!(page.total, 3);
    assert_eq!(page.items[0].1.id(), ids[1]);
    let beyond = work
        .planning_tasks(
            owner,
            &[],
            &[goal],
            PaginationOptions {
                limit: 1,
                offset: 9,
            },
        )
        .await?;
    assert_eq!(beyond.total, 3);
    assert!(beyond.items.is_empty());
    Ok(())
}

async fn assert_project_selection(
    goals: &GoalService,
    projects: &ProjectService,
    owner: Uuid,
    first_goal: Uuid,
    private_goal: Uuid,
    active: [Uuid; 2],
    archived: Uuid,
) -> DomainResult<()> {
    let second_goal = goals
        .create(owner, None, at(4), "Later", Presentation::default(), 0)
        .await?;
    let empty = projects
        .create(
            owner,
            None,
            at(5),
            Some(second_goal.id()),
            ProjectFields {
                title: "Empty".into(),
                ..Default::default()
            },
        )
        .await?;
    let scope = ProjectScope::Goals(vec![
        second_goal.id(),
        private_goal,
        Uuid::now_v7(),
        first_goal,
    ]);
    let mut expected = [active[0], active[1], empty.id()];
    expected.sort_unstable();
    // Each active project appears exactly once, independent of the number of
    // tasks, selector order and page boundaries. The fourth page is empty.
    for offset in 0..=3 {
        let page = projects
            .list(
                owner,
                scope.clone(),
                false,
                PaginationOptions { limit: 1, offset },
            )
            .await?;
        assert_eq!(page.total, 3);
        assert_eq!(page.items.len(), usize::from(offset < 3));
        assert_eq!(
            page.items.first().map(|project| project.id()),
            expected.get(offset as usize).copied()
        );
    }
    let page = projects
        .list(owner, scope.clone(), true, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id(), archived);
    goals.delete(edit(second_goal.record(), 6)).await?;
    let after = projects
        .list(owner, scope, false, PaginationOptions::default())
        .await?;
    assert_eq!(after.total, 2);
    assert!(
        after
            .items
            .iter()
            .all(|project| project.goal_id() == Some(first_goal))
    );
    Ok(())
}
