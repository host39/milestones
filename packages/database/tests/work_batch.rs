mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, GoalService, PaginationOptions, Priority, ProjectFields, ProjectHeader,
    ProjectPatch, ProjectService, ProjectStatus, Record, TaskBatch, TaskStatus, WorkFields,
    WorkHeader, WorkParent, WorkScope, WorkService,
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
async fn sqlite_batch() -> TestResult {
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
    let work = WorkService::new(Arc::new(SqliteWorkRepository::new(pool)));
    exercise(projects, work, Uuid::from_u128(1), Uuid::from_u128(2)).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_batch(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool)));
    exercise(projects, work, owner, other).await?;
    Ok(())
}

fn at(micros: i64) -> Timestamp {
    Timestamp::from_microsecond(micros).expect("fixture time")
}

fn edit(record: &Record, micros: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(micros),
    }
}

async fn exercise(
    projects: ProjectService,
    work: WorkService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Garden".into(),
                ..Default::default()
            },
        )
        .await?;
    let id = project.id();
    let parent = WorkParent::Project(id);
    let first = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0001);
    let second = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0002);
    for (order, (task, title)) in [(first, "Water"), (second, "Plant")]
        .into_iter()
        .enumerate()
    {
        let current = projects.get(owner, id).await?;
        work.create(
            parent,
            edit(current.record(), order as i64 + 1),
            Some(task),
            WorkFields {
                title: title.into(),
                order: order as u32,
                ..Default::default()
            },
        )
        .await?;
    }
    let batch = |user, time, a, b| {
        TaskBatch::new(
            user,
            at(time),
            vec![(second, b), (first, a)],
            Some(TaskStatus::Done),
            Some(Priority::High),
        )
    };
    assert_rejected_batches_rolled_back(
        &work,
        id,
        owner,
        first,
        [
            batch(owner, 3, 1, 2)?,
            batch(owner, 1, 1, 1)?,
            batch(other, 3, 1, 1)?,
        ],
    )
    .await?;
    let items = work.patch_tasks(id, batch(owner, 3, 1, 1)?).await?;
    assert_eq!(items.len(), 2);
    for (order, item) in items.iter().enumerate() {
        assert_eq!(item.fields().order, order as u32);
        assert_eq!(item.fields().details.priority, Priority::High);
        assert_eq!(item.status(), TaskStatus::Done);
        assert_eq!(item.record().revision(), 2);
        assert_eq!(&work.get(owner, parent, item.id()).await?, item);
    }
    assert_eq!(work.patch_tasks(id, batch(owner, 4, 2, 2)?).await?, items);
    assert!(work.patch_tasks(id, batch(owner, 4, 2, 1)?).await.is_err());
    assert_batch_activity(&work, owner, other, parent, first).await?;
    let completed = projects.get(owner, id).await?;
    assert_eq!(completed.status(), ProjectStatus::Completed);
    assert_eq!(completed.record().revision(), 4);
    reject_subtasks_and_archived_projects(&projects, &work, &completed, &items).await
}

async fn assert_batch_activity(
    work: &WorkService,
    owner: Uuid,
    other: Uuid,
    parent: WorkParent,
    first: Uuid,
) -> DomainResult<()> {
    let scope = WorkScope {
        parent,
        item_id: first,
    };
    let changes = work
        .activity(owner, scope, PaginationOptions::default())
        .await?;
    assert_eq!(changes.total, 2);
    assert_eq!(changes.items[1].changed_fields, ["status", "priority"]);
    assert_eq!(changes.items[1].user_id, owner);
    assert_eq!(
        work.activity(other, scope, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

async fn assert_rejected_batches_rolled_back(
    work: &WorkService,
    project: Uuid,
    owner: Uuid,
    first: Uuid,
    invalid_batches: [TaskBatch; 3],
) -> DomainResult<()> {
    let parent = WorkParent::Project(project);
    let scope = WorkScope {
        parent,
        item_id: first,
    };
    // Checking a stale revision or newer timestamp at the second task must leave the first intact.
    for batch in invalid_batches {
        assert!(work.patch_tasks(project, batch).await.is_err());
        assert_eq!(work.get(owner, parent, first).await?.record().revision(), 1);
        assert_eq!(work.progress(owner, parent).await?.done, 0);
        assert_eq!(
            work.activity(owner, scope, PaginationOptions::default())
                .await?
                .total,
            1
        );
    }
    Ok(())
}

async fn reject_subtasks_and_archived_projects(
    projects: &ProjectService,
    work: &WorkService,
    completed: &ProjectHeader,
    items: &[WorkHeader],
) -> DomainResult<()> {
    let id = completed.id();
    let owner = completed.record().owner();
    let parent = WorkParent::Project(id);
    let first = items[0].id();
    let second = items[1].id();
    let history = projects
        .activity(owner, id, PaginationOptions::default())
        .await?;
    assert_eq!(history.total, 4);
    assert_eq!(history.items[1].changed_fields, ["progress"]);
    assert_eq!(history.items[3].changed_fields, ["status", "progress"]);
    assert_eq!(history.items[3].user_id, owner);
    let subtask = work
        .create(
            WorkParent::Task {
                project_id: id,
                task_id: second,
            },
            edit(items[1].record(), 4),
            None,
            WorkFields {
                title: "Prune".into(),
                ..Default::default()
            },
        )
        .await?;
    let mixed = TaskBatch::new(
        owner,
        at(5),
        vec![(first, 2), (subtask.id(), 1)],
        None,
        Some(Priority::Low),
    )?;
    assert!(work.patch_tasks(id, mixed).await.is_err());
    assert_eq!(work.get(owner, parent, first).await?, items[0]);
    let archived = projects
        .update(
            edit(completed.record(), 5),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    let archived_batch = TaskBatch::new(
        owner,
        at(6),
        vec![(first, 2), (second, 3)],
        Some(TaskStatus::Done),
        Some(Priority::High),
    )?;
    assert!(work.patch_tasks(id, archived_batch).await.is_err());
    projects.delete(edit(archived.record(), 7)).await?;
    assert_cascade_activity(
        work,
        owner,
        WorkScope {
            parent,
            item_id: first,
        },
        WorkScope {
            parent: WorkParent::Task {
                project_id: id,
                task_id: second,
            },
            item_id: subtask.id(),
        },
    )
    .await
}

async fn assert_cascade_activity(
    work: &WorkService,
    owner: Uuid,
    task: WorkScope,
    subtask: WorkScope,
) -> DomainResult<()> {
    for (target, total) in [(task, 3), (subtask, 2)] {
        let history = work
            .activity(owner, target, PaginationOptions::default())
            .await?;
        assert_eq!(history.total, total);
        let entry = history.items.last().expect("cascade");
        assert_eq!(entry.changed_fields, ["deletedAt"]);
        assert_eq!(entry.occurred_at, at(7));
        assert_eq!(entry.user_id, owner);
    }
    Ok(())
}
