//! SQLx creates one private database per test on the disposable PostgreSQL service.

mod common;

use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    DomainResult, Edit, Estimate, GoalService, PaginationOptions, Priority, Progress,
    ProjectFields, ProjectHeader, ProjectService, ProjectStatus, Record, Schedule, TaskDetails,
    TaskStatus, WorkFields, WorkHeader, WorkParent, WorkPatch, WorkRepository, WorkScope,
    WorkService,
};
use milestones_database::repositories::{PgGoalRepository, PgProjectRepository, PgWorkRepository};
use sqlx::{PgPool, query, query_as};
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn at(micros: i64) -> Timestamp {
    Timestamp::from_microsecond(micros).expect("valid fixture clock")
}

fn edit(record: &Record, micros: i64) -> Edit {
    Edit {
        owner: record.owner(),
        actor: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(micros),
    }
}

fn fields(title: &str) -> WorkFields {
    WorkFields {
        title: title.into(),
        ..Default::default()
    }
}

fn services(pool: &PgPool) -> (ProjectService, WorkService) {
    (
        ProjectService::new(
            Arc::new(PgProjectRepository::new(pool.clone())),
            Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
                pool.clone(),
            )))),
        ),
        WorkService::new(Arc::new(PgWorkRepository::new(pool.clone()))),
    )
}

async fn project(projects: &ProjectService, owner: Uuid) -> DomainResult<ProjectHeader> {
    projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Race".into(),
                ..Default::default()
            },
        )
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn creation_checks_the_exact_parent_clock_revision_and_identity(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let (projects, work) = services(&pool);
    let repo = PgWorkRepository::new(pool);
    let project = project(&projects, owner).await?;
    let parent = WorkParent::Project(project.id());
    let add = edit(project.record(), 1);
    let task = WorkHeader::new(Record::new(owner, None, add.at)?, fields("Run"))?;
    for invalid in [
        Edit {
            id: task.id(),
            ..add
        },
        Edit { at: at(2), ..add },
        Edit {
            expected_revision: 2,
            ..add
        },
        Edit {
            owner: other_owner,
            ..add
        },
    ] {
        assert!(repo.create(parent, invalid, &task).await.is_err());
    }
    assert_eq!(work.progress(owner, parent).await?, Progress::default());
    assert_eq!(projects.get(owner, project.id()).await?, project);
    repo.create(parent, add, &task).await?;
    let stale = work.create(parent, add, None, fields("Late")).await;
    assert_eq!(stale.unwrap_err().code(), "STALE_REVISION");
    let latest = projects.get(owner, project.id()).await?;
    let duplicate = work
        .create(
            parent,
            edit(latest.record(), 2),
            Some(project.id()),
            fields("Duplicate"),
        )
        .await;
    assert_eq!(duplicate.unwrap_err().code(), "DUPLICATE_ID");
    assert_eq!(projects.get(owner, project.id()).await?, latest);
    assert_eq!(work.get(owner, parent, task.id()).await?, task);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn round_trips_planning_fields_and_scopes_manual_order(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let (projects, work) = services(&pool);
    let first = project(&projects, owner).await?;
    let other = project(&projects, owner).await?;
    let parent = WorkParent::Project(first.id());
    let id = Uuid::now_v7();
    let metadata = WorkFields {
        title: " Sprint ".into(),
        details: TaskDetails {
            description: "Warm up\nthen run 🏃".into(),
            priority: Priority::Urgent,
            schedule: Schedule::new(Some(date(1, 1, 1)), Some(date(9999, 12, 31)))?,
            estimate: Some(Estimate::new(13.25)?),
            tracked_minutes: Some(u32::MAX),
        },
        order: u32::MAX,
    };
    let item = work
        .create(parent, edit(first.record(), 1), Some(id), metadata)
        .await?;
    assert_eq!(item.id(), id);
    assert_eq!(work.get(owner, parent, id).await?, item);
    let unchanged = work
        .update(
            parent,
            edit(item.record(), 2),
            WorkPatch {
                title: Some(" Sprint ".into()),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(unchanged, item);
    let latest = projects.get(owner, first.id()).await?;
    let earlier = work
        .create(parent, edit(latest.record(), 2), None, fields("Warm up"))
        .await?;
    let page = work
        .list(
            owner,
            parent,
            PaginationOptions {
                limit: 1,
                offset: 0,
            },
        )
        .await?;
    assert_eq!(page.total, 2);
    assert_eq!(page.items, [earlier]);
    assert_eq!(
        work.get(other_owner, parent, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let wrong = WorkParent::Project(other.id());
    assert_eq!(
        work.get(owner, wrong, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let misplaced = WorkParent::Task {
        project_id: other.id(),
        task_id: id,
    };
    assert!(
        work.create(misplaced, edit(item.record(), 3), None, fields("Wrong"))
            .await
            .is_err()
    );
    assert!(work.progress(owner, misplaced).await.is_err());
    assert!(
        work.list(other_owner, parent, PaginationOptions::default())
            .await
            .is_err()
    );
    let before = projects.get(owner, first.id()).await?;
    let task = work
        .update(
            parent,
            edit(item.record(), 3),
            WorkPatch {
                title: Some("Run".into()),
                status: Some(TaskStatus::InProgress),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(work.get(owner, parent, id).await?, task);
    assert_eq!(projects.get(owner, first.id()).await?, before);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn competing_edits_serialize_project_completion_and_reopening(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let (projects, work) = services(&pool);
    let project = project(&projects, owner).await?;
    let parent = WorkParent::Project(project.id());
    let add = edit(project.record(), 1);
    let (left, right) = tokio::join!(
        work.create(parent, add, None, fields("Left")),
        work.create(parent, add, None, fields("Right")),
    );
    let first = match (left, right) {
        (Ok(item), Err(error)) | (Err(error), Ok(item)) => {
            assert_eq!(error.code(), "STALE_REVISION");
            item
        }
        result => panic!("expected one creator, got {result:?}"),
    };
    let latest = projects.get(owner, project.id()).await?;
    let second = work
        .create(parent, edit(latest.record(), 2), None, fields("Other"))
        .await?;
    let (first, second) = tokio::try_join!(
        work.update(
            parent,
            edit(first.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            }
        ),
        work.update(
            parent,
            edit(second.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            }
        ),
    )?;
    let complete = projects.get(owner, project.id()).await?;
    assert_eq!(complete.status(), ProjectStatus::Completed);
    assert_eq!(complete.record().revision(), 5);
    assert_eq!(
        work.progress(owner, parent).await?,
        Progress { done: 2, total: 2 }
    );
    let reopen = edit(first.record(), 4);
    let reopened = work
        .update(
            parent,
            reopen,
            WorkPatch {
                title: Some("Again".into()),
                status: Some(TaskStatus::Todo),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        work.delete(parent, reopen).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(
        projects.get(owner, project.id()).await?.status(),
        ProjectStatus::InProgress
    );
    work.delete(parent, edit(reopened.record(), 5)).await?;
    assert_eq!(
        projects.get(owner, project.id()).await?.status(),
        ProjectStatus::Completed
    );
    work.delete(parent, edit(second.record(), 6)).await?;
    assert_eq!(
        projects.get(owner, project.id()).await?.status(),
        ProjectStatus::Open
    );
    Ok(())
}

async fn state(pool: &PgPool, id: Uuid) -> sqlx::Result<(i64, Option<i64>)> {
    query_as("SELECT revision,deleted_at FROM records WHERE id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn leaves_bump_only_the_task_and_delete_atomically(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let (projects, work) = services(&pool);
    let project = project(&projects, owner).await?;
    let tasks = WorkParent::Project(project.id());
    let task = work
        .create(tasks, edit(project.record(), 1), None, fields("Run"))
        .await?;
    let before = projects.get(owner, project.id()).await?;
    let leaves = WorkParent::Task {
        project_id: project.id(),
        task_id: task.id(),
    };
    let leaf = work
        .create(leaves, edit(task.record(), 2), None, fields("Stretch"))
        .await?;
    let deeper = WorkParent::Task {
        project_id: project.id(),
        task_id: leaf.id(),
    };
    assert!(
        work.create(deeper, edit(leaf.record(), 3), None, fields("Too deep"))
            .await
            .is_err()
    );
    let completed = work
        .update(
            leaves,
            edit(leaf.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        work.progress(owner, leaves).await?,
        Progress { done: 1, total: 1 }
    );
    assert_eq!(
        work.progress(owner, tasks).await?,
        Progress { done: 0, total: 1 }
    );
    let task = work.get(owner, tasks, task.id()).await?;
    assert_eq!(task.record().revision(), 3);
    assert_eq!(task.status(), TaskStatus::Todo);
    let renamed = work
        .update(
            leaves,
            edit(completed.record(), 8),
            WorkPatch {
                title: Some("Stretch again".into()),
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(work.get(owner, tasks, task.id()).await?, task);
    assert_eq!(projects.get(owner, project.id()).await?, before);
    assert!(work.delete(tasks, edit(task.record(), 4)).await.is_err());
    assert_eq!(work.get(owner, tasks, task.id()).await?, task);
    assert_eq!(work.get(owner, leaves, leaf.id()).await?, renamed);
    assert_eq!(projects.get(owner, project.id()).await?, before);
    let scope = WorkScope {
        parent: leaves,
        item_id: leaf.id(),
    };
    assert_eq!(
        work.activity(owner, scope, PaginationOptions::default())
            .await?
            .total,
        3
    );
    let revise = |revision| {
        query("UPDATE records SET revision = $1 WHERE id = $2")
            .bind(revision)
            .bind(leaf.id())
            .execute(&pool)
    };
    revise(i64::MAX).await?;
    assert_eq!(
        work.delete(tasks, edit(task.record(), 9))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(work.get(owner, tasks, task.id()).await?, task);
    assert_eq!(state(&pool, leaf.id()).await?, (i64::MAX, None));
    assert_eq!(projects.get(owner, project.id()).await?, before);
    revise(renamed.record().revision()).await?;
    work.delete(tasks, edit(task.record(), 9)).await?;
    let history = work
        .activity(
            owner,
            scope,
            PaginationOptions {
                limit: 2,
                offset: 2,
            },
        )
        .await?;
    assert_eq!(history.total, 4);
    assert_eq!(history.items[0].changed_fields, ["title"]);
    assert_eq!(history.items[1].changed_fields, ["deletedAt"]);
    assert_eq!(history.items[1].occurred_at, at(9));
    assert_eq!(state(&pool, task.id()).await?, (4, Some(9)));
    assert_eq!(state(&pool, leaf.id()).await?, (4, Some(9)));
    assert!(work.progress(owner, leaves).await.is_err());
    assert_eq!(work.progress(owner, tasks).await?, Progress::default());
    Ok(())
}

// Observe actual waiters on this test's own locks instead of assuming a scheduler order.
async fn waiting_writer(connection: &mut sqlx::PgConnection, blocker: i32) -> i32 {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let pid: Option<i32> = sqlx::query_scalar(
                "SELECT pid FROM pg_locks WHERE NOT granted AND $1 = ANY(pg_blocking_pids(pid)) LIMIT 1"
            )
            .bind(blocker)
            .fetch_optional(&mut *connection)
            .await
            .expect("read PostgreSQL lock waiters");
            if let Some(pid) = pid {
                return pid;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await.expect("writer should wait for the held row lock")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn waiting_writer_observes_completion_before_reopening(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let (projects, work) = services(&pool);
    let project = project(&projects, owner).await?;
    let parent = WorkParent::Project(project.id());
    let first = work
        .create(parent, edit(project.record(), 1), None, fields("First"))
        .await?;
    let latest = projects.get(owner, project.id()).await?;
    let second = work
        .create(parent, edit(latest.record(), 2), None, fields("Second"))
        .await?;
    let first = work
        .update(
            parent,
            edit(first.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
        )
        .await?;

    // Hold the last incomplete task. Its completion will own the project lock
    // before the reopen starts and will commit while the reopen is waiting.
    let mut hold = pool.begin().await?;
    let pid: i32 =
        sqlx::query_scalar("SELECT pg_backend_pid() FROM records WHERE id = $1 FOR UPDATE")
            .bind(second.id())
            .fetch_one(&mut *hold)
            .await?;
    let complete = work.update(
        parent,
        edit(second.record(), 4),
        WorkPatch {
            status: Some(TaskStatus::Done),
            ..Default::default()
        },
    );
    let reopen = async {
        let completing = waiting_writer(&mut hold, pid).await;
        let release = async {
            waiting_writer(&mut hold, completing).await;
            hold.commit().await
        };
        tokio::join!(
            work.update(
                parent,
                edit(first.record(), 5),
                WorkPatch {
                    status: Some(TaskStatus::Todo),
                    ..Default::default()
                }
            ),
            release
        )
    };
    let (completed, (reopened, released)) = tokio::join!(complete, reopen);
    released?;
    completed?;
    reopened?;
    let result = projects.get(owner, project.id()).await?;
    assert_eq!(result.status(), ProjectStatus::InProgress);
    assert_eq!(result.record().revision(), 6);
    assert_eq!(
        work.progress(owner, parent).await?,
        Progress { done: 1, total: 2 }
    );
    Ok(())
}
