mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, Estimate, GoalService, Progress, ProjectFields, ProjectHeader,
    ProjectService, ProjectStatus, Record, TaskDetails, TaskStatus, WeightedProgress, WorkFields,
    WorkHeader, WorkParent, WorkPatch, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgGoalRepository, PgProjectRepository, PgWorkRepository, SqliteGoalRepository,
    SqliteProjectRepository, SqliteWorkRepository,
};
use sqlx::PgPool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn edit(record: &Record) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: Timestamp::UNIX_EPOCH,
    }
}

async fn project(service: &ProjectService, owner: Uuid) -> DomainResult<ProjectHeader> {
    service
        .create(
            owner,
            None,
            Timestamp::UNIX_EPOCH,
            None,
            ProjectFields {
                title: "Training plan".into(),
                ..ProjectFields::default()
            },
        )
        .await
}

async fn add(
    work: &WorkService,
    parent: WorkParent,
    record: &Record,
    estimate: Option<f64>,
) -> DomainResult<WorkHeader> {
    work.create(
        parent,
        edit(record),
        None,
        WorkFields {
            title: "Training".into(),
            details: TaskDetails {
                estimate: estimate.map(Estimate::new).transpose()?,
                ..TaskDetails::default()
            },
            ..WorkFields::default()
        },
    )
    .await
}

async fn add_unweighted_tasks(
    projects: &ProjectService,
    work: &WorkService,
    plan: &ProjectHeader,
) -> DomainResult<()> {
    let owner = plan.record().owner();
    let id = plan.id();
    let parent = WorkParent::Project(id);
    let unset = add(work, parent, plan.record(), None).await?;
    let current = projects.get(owner, id).await?;
    add(work, parent, current.record(), Some(0.0)).await?;
    let steps = WorkParent::Task {
        project_id: id,
        task_id: unset.id(),
    };
    let step = add(work, steps, unset.record(), Some(30.0)).await?;
    work.update(
        steps,
        edit(step.record()),
        WorkPatch {
            status: Some(TaskStatus::Done),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(projects.weighted_progress(owner, id).await?, None);
    Ok(())
}

async fn check_progress(
    projects: ProjectService,
    work: WorkService,
    (owner, other_owner): (Uuid, Uuid),
) -> DomainResult<()> {
    let plan = project(&projects, owner).await?;
    let id = plan.id();
    let parent = WorkParent::Project(id);
    assert_eq!(projects.weighted_progress(owner, id).await?, None);

    add_unweighted_tasks(&projects, &work, &plan).await?;
    let current = projects.get(owner, id).await?;
    let done = add(&work, parent, current.record(), Some(1.25)).await?;
    work.update(
        parent,
        edit(done.record()),
        WorkPatch {
            status: Some(TaskStatus::Done),
            ..Default::default()
        },
    )
    .await?;
    let current = projects.get(owner, id).await?;
    let todo = add(&work, parent, current.record(), Some(3.75)).await?;
    let other = project(&projects, owner).await?;
    add(
        &work,
        WorkParent::Project(other.id()),
        other.record(),
        Some(20.0),
    )
    .await?;
    assert_eq!(
        projects.weighted_progress(owner, id).await?,
        WeightedProgress::new(1.25, 5.0)?
    );

    work.delete(parent, edit(todo.record())).await?;
    let progress = projects
        .weighted_progress(owner, id)
        .await?
        .expect("positive estimate");
    assert_eq!(progress.fraction(), 1.0);
    assert_eq!(progress.total_points(), 1.25);
    assert_eq!(
        work.progress(owner, parent).await?,
        Progress { done: 1, total: 3 }
    );
    let current = projects.get(owner, id).await?;
    assert_eq!(current.status(), ProjectStatus::Open);

    check_scope(&projects, &current, other_owner).await
}

async fn check_scope(
    projects: &ProjectService,
    current: &ProjectHeader,
    other_owner: Uuid,
) -> DomainResult<()> {
    let owner = current.record().owner();
    let id = current.id();
    assert_eq!(
        projects
            .weighted_progress(other_owner, id)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    projects.delete(edit(current.record())).await?;
    assert_eq!(
        projects
            .weighted_progress(owner, id)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_projects_report_weighted_progress() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    check_progress(
        ProjectService::new(
            Arc::new(SqliteProjectRepository::new(pool.clone())),
            Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
                pool.clone(),
            )))),
        ),
        WorkService::new(Arc::new(SqliteWorkRepository::new(pool))),
        (Uuid::from_u128(1), Uuid::from_u128(2)),
    )
    .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_projects_report_weighted_progress(pool: PgPool) -> TestResult {
    let accounts = owners(&pool).await?;
    check_progress(
        ProjectService::new(
            Arc::new(PgProjectRepository::new(pool.clone())),
            Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
                pool.clone(),
            )))),
        ),
        WorkService::new(Arc::new(PgWorkRepository::new(pool))),
        accounts,
    )
    .await?;
    Ok(())
}
