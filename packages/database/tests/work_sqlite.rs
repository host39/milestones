use std::path::PathBuf;
use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    DomainResult, Edit, Estimate, GoalService, PaginationOptions, Priority, Progress,
    ProjectFields, ProjectHeader, ProjectService, ProjectStatus, Record, Schedule, TaskDetails,
    TaskStatus, WorkFields, WorkHeader, WorkParent, WorkPatch, WorkScope, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    SqliteGoalRepository, SqliteProjectRepository, SqliteWorkRepository,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::types::Uuid;
use sqlx::{SqlitePool, query, query_as, query_scalar};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const OWNER: Uuid = Uuid::from_u128(1);
const OTHER_OWNER: Uuid = Uuid::from_u128(2);

struct TestDirectory(PathBuf);

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn connect(options: SqliteConnectOptions) -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.foreign_keys(true))
        .await?;
    assert_eq!(
        query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await?,
        1
    );
    Ok(pool)
}

async fn database() -> Result<SqlitePool, Box<dyn std::error::Error>> {
    let pool = connect(SqliteConnectOptions::new().in_memory(true)).await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    Ok(pool)
}

fn at(microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(microseconds).expect("valid fixture timestamp")
}

fn edit(record: &Record, microseconds: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(microseconds),
    }
}

fn projects(pool: &SqlitePool) -> ProjectService {
    ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
            pool.clone(),
        )))),
    )
}

fn work(pool: &SqlitePool) -> WorkService {
    WorkService::new(Arc::new(SqliteWorkRepository::new(pool.clone())))
}

async fn new_project(service: &ProjectService, owner: Uuid) -> DomainResult<ProjectHeader> {
    service
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Physical Health".into(),
                ..ProjectFields::default()
            },
        )
        .await
}

fn fields(title: &str, order: u32) -> WorkFields {
    WorkFields {
        title: title.into(),
        order,
        ..WorkFields::default()
    }
}

fn steps(project: Uuid, task: Uuid) -> WorkParent {
    WorkParent::Task {
        project_id: project,
        task_id: task,
    }
}

async fn add(
    service: &WorkService,
    parent: WorkParent,
    record: &Record,
    microseconds: i64,
    title: &str,
) -> DomainResult<WorkHeader> {
    service
        .create(parent, edit(record, microseconds), None, fields(title, 0))
        .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::FromRow)]
struct Lifecycle {
    revision: i64,
    updated_at: i64,
    deleted_at: Option<i64>,
}

async fn lifecycle(pool: &SqlitePool, id: Uuid) -> Result<Lifecycle, sqlx::Error> {
    query_as("SELECT revision, updated_at, deleted_at FROM records WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
}

#[tokio::test]
async fn sqlite_work_round_trips_metadata_and_lists_only_ordered_siblings() -> TestResult {
    let pool = database().await?;
    let projects = projects(&pool);
    let work = work(&pool);
    let project = new_project(&projects, OWNER).await?;
    let other_project = new_project(&projects, OWNER).await?;
    let foreign = new_project(&projects, OTHER_OWNER).await?;
    let parent = WorkParent::Project(project.id());
    let first_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0011);
    let second_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0012);
    let rich = WorkFields {
        title: "Exercise 🏃".into(),
        details: TaskDetails {
            description: "Take a **steady** pace.\nWarm up first.".into(),
            priority: Priority::Urgent,
            schedule: Schedule::new(Some(date(2028, 2, 29)), Some(date(2028, 2, 29)))?,
            estimate: Some(Estimate::new(2.5)?),
            tracked_minutes: Some(u32::MAX),
        },
        order: u32::MAX,
    };
    let task = work
        .create(
            parent,
            edit(project.record(), 1),
            Some(second_id),
            rich.clone(),
        )
        .await?;
    let current = projects.get(OWNER, project.id()).await?;
    let tied = work
        .create(
            parent,
            edit(current.record(), 2),
            Some(first_id),
            fields("Walk", u32::MAX),
        )
        .await?;
    let current = projects.get(OWNER, project.id()).await?;
    let earlier = add(&work, parent, current.record(), 3, "Stretch").await?;
    let leaf_fields = WorkFields {
        title: "Warm up".into(),
        ..rich.clone()
    };
    let leaf_parent = steps(project.id(), task.id());
    let leaf = work
        .create(
            leaf_parent,
            edit(task.record(), 4),
            None,
            leaf_fields.clone(),
        )
        .await?;
    let leaf_tied = work
        .create(
            steps(project.id(), tied.id()),
            edit(tied.record(), 4),
            None,
            fields("Other leaf", 0),
        )
        .await?;
    let other = add(
        &work,
        WorkParent::Project(other_project.id()),
        other_project.record(),
        1,
        "Other project",
    )
    .await?;
    let private = add(
        &work,
        WorkParent::Project(foreign.id()),
        foreign.record(),
        1,
        "Private",
    )
    .await?;

    let stored = work.get(OWNER, parent, task.id()).await?;
    assert_eq!(stored.fields(), &rich);
    assert_eq!(stored.status(), TaskStatus::Todo);
    assert_eq!(stored.record().created_at(), at(1));
    assert_eq!(
        work.get(OWNER, leaf_parent, leaf.id()).await?.fields(),
        &leaf_fields
    );
    let page = work
        .list(
            OWNER,
            parent,
            PaginationOptions {
                limit: 2,
                offset: 1,
            },
        )
        .await?;
    assert_eq!(page.total, 3);
    assert_eq!(
        page.items.iter().map(WorkHeader::id).collect::<Vec<_>>(),
        [tied.id(), task.id()]
    );
    let all = work
        .list(OWNER, parent, PaginationOptions::default())
        .await?;
    assert_eq!(all.items[0].id(), earlier.id());
    let leaf_page = work
        .list(OWNER, leaf_parent, PaginationOptions::default())
        .await?;
    assert_eq!(leaf_page.total, 1);
    assert_eq!(leaf_page.items[0].id(), leaf.id());

    let before_reorder = projects.get(OWNER, project.id()).await?;
    work.update(
        parent,
        edit(stored.record(), 5),
        WorkPatch {
            order: Some(1),
            ..Default::default()
        },
    )
    .await?;
    let reordered = work
        .list(OWNER, parent, PaginationOptions::default())
        .await?;
    assert_eq!(
        reordered
            .items
            .iter()
            .map(WorkHeader::id)
            .collect::<Vec<_>>(),
        [earlier.id(), task.id(), tied.id()]
    );
    assert_eq!(projects.get(OWNER, project.id()).await?, before_reorder);

    for (owner, scope, id) in [
        (OTHER_OWNER, parent, task.id()),
        (OWNER, parent, private.id()),
        (OWNER, parent, other.id()),
        (OWNER, parent, leaf.id()),
        (OWNER, leaf_parent, leaf_tied.id()),
        (OWNER, steps(other_project.id(), task.id()), leaf.id()),
    ] {
        assert_eq!(
            work.get(owner, scope, id).await.unwrap_err().code(),
            "ENTITY_NOT_FOUND"
        );
    }
    assert!(
        work.list(OTHER_OWNER, parent, PaginationOptions::default())
            .await
            .is_err()
    );
    assert!(
        work.progress(OWNER, steps(other_project.id(), task.id()))
            .await
            .is_err()
    );
    assert!(
        add(
            &work,
            steps(project.id(), leaf.id()),
            leaf.record(),
            5,
            "Too deep"
        )
        .await
        .is_err()
    );
    assert!(
        add(
            &work,
            WorkParent::Project(other_project.id()),
            current.record(),
            5,
            "Wrong parent edit"
        )
        .await
        .is_err()
    );
    assert!(
        work.update(
            steps(project.id(), tied.id()),
            edit(leaf.record(), 5),
            WorkPatch {
                title: Some("Wrong sibling".into()),
                order: Some(0),
                status: Some(TaskStatus::Done),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert_eq!(
        work.get(OWNER, leaf_parent, leaf.id()).await?.record(),
        leaf.record()
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_work_versions_only_immediate_progress_and_reopens_projects() -> TestResult {
    let pool = database().await?;
    let projects = projects(&pool);
    let work = work(&pool);
    let project = new_project(&projects, OWNER).await?;
    let parent = WorkParent::Project(project.id());
    assert_eq!(
        work.progress(OWNER, parent).await?,
        Progress { done: 0, total: 0 }
    );
    assert_eq!(project.status(), ProjectStatus::Open);
    let todo = add(&work, parent, project.record(), 1, "Exercise").await?;
    let started = projects.get(OWNER, project.id()).await?;
    assert_eq!(started.record().revision(), 2);
    let changed = work
        .update(
            parent,
            edit(todo.record(), 2),
            WorkPatch {
                title: Some(" Exercise ".into()),
                order: Some(8),
                status: Some(TaskStatus::InProgress),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(changed.fields().title, "Exercise");
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(
        projects.get(OWNER, project.id()).await?.record(),
        started.record()
    );
    let no_op = work
        .update(
            parent,
            edit(changed.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::InProgress),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(no_op.record(), changed.record());
    assert_eq!(
        work.update(
            parent,
            edit(todo.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::InProgress),
                ..Default::default()
            }
        )
        .await
        .unwrap_err()
        .code(),
        "STALE_REVISION"
    );

    let leaf_parent = steps(project.id(), todo.id());
    let leaf = add(&work, leaf_parent, changed.record(), 4, "Warm up").await?;
    let with_leaf = work.get(OWNER, parent, todo.id()).await?;
    assert_eq!(with_leaf.record().revision(), 3);
    work.update(
        leaf_parent,
        edit(leaf.record(), 5),
        WorkPatch {
            status: Some(TaskStatus::Done),
            ..Default::default()
        },
    )
    .await?;
    let leaf_done = work.get(OWNER, parent, todo.id()).await?;
    assert_eq!(leaf_done.record().revision(), 4);
    assert_eq!(leaf_done.status(), TaskStatus::InProgress);
    assert_eq!(
        work.progress(OWNER, leaf_parent).await?,
        Progress { done: 1, total: 1 }
    );
    assert_eq!(
        work.progress(OWNER, parent).await?,
        Progress { done: 0, total: 1 }
    );
    assert_eq!(
        projects.get(OWNER, project.id()).await?.record(),
        started.record()
    );

    let finished_task = work
        .update(
            parent,
            edit(leaf_done.record(), 6),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
        )
        .await?;
    let complete = projects.get(OWNER, project.id()).await?;
    assert_eq!(complete.status(), ProjectStatus::Completed);
    assert_eq!(complete.record().revision(), 3);
    let second = add(&work, parent, complete.record(), 7, "Cool down").await?;
    let reopened = projects.get(OWNER, project.id()).await?;
    assert_eq!(reopened.status(), ProjectStatus::InProgress);
    assert_eq!(reopened.record().revision(), 4);
    assert_eq!(
        work.progress(OWNER, parent).await?,
        Progress { done: 1, total: 2 }
    );
    work.delete(parent, edit(second.record(), 8)).await?;
    let complete = projects.get(OWNER, project.id()).await?;
    assert_eq!(complete.status(), ProjectStatus::Completed);
    assert_eq!(complete.record().revision(), 5);

    let reopened_task = work
        .update(
            parent,
            edit(finished_task.record(), 9),
            WorkPatch {
                status: Some(TaskStatus::Todo),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        projects.get(OWNER, project.id()).await?.status(),
        ProjectStatus::InProgress
    );
    let finished_again = work
        .update(
            parent,
            edit(reopened_task.record(), 10),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
        )
        .await?;
    work.delete(parent, edit(finished_again.record(), 11))
        .await?;
    let empty = projects.get(OWNER, project.id()).await?;
    assert_eq!(empty.status(), ProjectStatus::Open);
    assert_eq!(empty.record().revision(), 8);
    assert_eq!(
        work.progress(OWNER, parent).await?,
        Progress { done: 0, total: 0 }
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_work_deletion_cascades_only_to_live_children() -> TestResult {
    let pool = database().await?;
    let projects = projects(&pool);
    let work = work(&pool);
    let project = new_project(&projects, OWNER).await?;
    let parent = WorkParent::Project(project.id());
    let task = add(&work, parent, project.record(), 1, "Exercise").await?;
    let current = projects.get(OWNER, project.id()).await?;
    let sibling = add(&work, parent, current.record(), 2, "Stretch later").await?;
    let leaf_parent = steps(project.id(), task.id());
    let live = add(&work, leaf_parent, task.record(), 3, "Warm up").await?;
    let current = work.get(OWNER, parent, task.id()).await?;
    let old = add(&work, leaf_parent, current.record(), 4, "Old step").await?;
    work.delete(leaf_parent, edit(old.record(), 6)).await?;
    let old_tombstone = lifecycle(&pool, old.id()).await?;
    assert_eq!(
        old_tombstone,
        Lifecycle {
            revision: 2,
            updated_at: 6,
            deleted_at: Some(6)
        }
    );
    assert_eq!(
        projects.get(OWNER, project.id()).await?.record().revision(),
        3
    );
    let current = work.get(OWNER, parent, task.id()).await?;
    assert_eq!(current.record().revision(), 4);

    work.delete(parent, edit(current.record(), 6)).await?;
    assert_eq!(
        lifecycle(&pool, task.id()).await?,
        Lifecycle {
            revision: 5,
            updated_at: 6,
            deleted_at: Some(6)
        }
    );
    assert_eq!(
        lifecycle(&pool, live.id()).await?,
        Lifecycle {
            revision: 2,
            updated_at: 6,
            deleted_at: Some(6)
        }
    );
    assert_eq!(lifecycle(&pool, old.id()).await?, old_tombstone);
    // Both deletions have the same timestamp. The old tombstone must not be recorded twice.
    for item_id in [live.id(), old.id()] {
        let scope = WorkScope {
            parent: leaf_parent,
            item_id,
        };
        let history = work
            .activity(OWNER, scope, PaginationOptions::default())
            .await?;
        assert_eq!(history.total, 2);
        assert_eq!(history.items[1].changed_fields, ["deletedAt"]);
        assert_eq!(history.items[1].occurred_at, at(6));
    }
    assert_eq!(work.get(OWNER, parent, sibling.id()).await?, sibling);
    assert!(work.get(OWNER, leaf_parent, live.id()).await.is_err());
    assert!(work.progress(OWNER, leaf_parent).await.is_err());
    assert_eq!(
        projects.get(OWNER, project.id()).await?.record().revision(),
        4
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_work_failures_roll_back_parent_and_descendant_writes() -> TestResult {
    let pool = database().await?;
    let projects = projects(&pool);
    let work = work(&pool);
    let project = new_project(&projects, OWNER).await?;
    let parent = WorkParent::Project(project.id());
    let task = add(&work, parent, project.record(), 1, "Exercise").await?;
    let current = projects.get(OWNER, project.id()).await?;
    assert!(
        work.create(
            parent,
            edit(current.record(), 2),
            Some(task.id()),
            fields("Duplicate", 0)
        )
        .await
        .is_err()
    );
    assert_eq!(projects.get(OWNER, project.id()).await?, current);

    let leaf_parent = steps(project.id(), task.id());
    let safe = add(&work, leaf_parent, task.record(), 2, "Warm up").await?;
    let current_task = work.get(OWNER, parent, task.id()).await?;
    let unsafe_leaf = add(&work, leaf_parent, current_task.record(), 3, "Stretch").await?;
    let current_task = work.get(OWNER, parent, task.id()).await?;
    for (revision, updated_at) in [(i64::MAX, 3), (1, 20)] {
        query("UPDATE records SET revision = ?, updated_at = ? WHERE id = ?")
            .bind(revision)
            .bind(updated_at)
            .bind(unsafe_leaf.id())
            .execute(&pool)
            .await?;
        let before = lifecycle(&pool, unsafe_leaf.id()).await?;
        assert!(
            work.delete(parent, edit(current_task.record(), 5))
                .await
                .is_err()
        );
        assert_eq!(work.get(OWNER, parent, task.id()).await?, current_task);
        assert_eq!(work.get(OWNER, leaf_parent, safe.id()).await?, safe);
        let scope = WorkScope {
            parent: leaf_parent,
            item_id: safe.id(),
        };
        assert_eq!(
            work.activity(OWNER, scope, PaginationOptions::default())
                .await?
                .total,
            1
        );
        assert_eq!(lifecycle(&pool, unsafe_leaf.id()).await?, before);
        assert_eq!(projects.get(OWNER, project.id()).await?, current);
    }

    query("UPDATE records SET revision = ? WHERE id = ?")
        .bind(i64::MAX)
        .bind(project.id())
        .execute(&pool)
        .await?;
    assert!(
        work.update(
            parent,
            edit(current_task.record(), 6),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    assert_eq!(work.get(OWNER, parent, task.id()).await?, current_task);
    let blocked_parent = projects.get(OWNER, project.id()).await?;
    assert_eq!(blocked_parent.status(), ProjectStatus::Open);
    assert_eq!(
        blocked_parent.record().updated_at(),
        current.record().updated_at()
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_parallel_work_uses_parent_cas_and_preserves_both_completions() -> TestResult {
    let path = std::env::temp_dir().join(format!("milestones-work-cas-{}", Uuid::now_v7()));
    std::fs::create_dir(&path)?;
    let directory = TestDirectory(path);
    let options = SqliteConnectOptions::new().filename(directory.0.join("work.sqlite"));
    let first_pool = connect(options.clone().create_if_missing(true)).await?;
    SQLITE_MIGRATOR.run(&first_pool).await?;
    let second_pool = connect(options).await?;
    let projects = projects(&first_pool);
    let first = work(&first_pool);
    let second = work(&second_pool);
    let project = new_project(&projects, OWNER).await?;
    let parent = WorkParent::Project(project.id());
    let (left, right) = tokio::join!(
        add(&first, parent, project.record(), 1, "Run"),
        add(&second, parent, project.record(), 1, "Swim"),
    );
    let (winner, retry_title) = match (left, right) {
        (Ok(winner), Err(error)) => {
            assert_eq!(error.code(), "STALE_REVISION");
            (winner, "Swim")
        }
        (Err(error), Ok(winner)) => {
            assert_eq!(error.code(), "STALE_REVISION");
            (winner, "Run")
        }
        results => panic!("one creation should win the parent revision: {results:?}"),
    };
    let current = projects.get(OWNER, project.id()).await?;
    assert_eq!(current.record().revision(), 2);
    assert_eq!(
        first.progress(OWNER, parent).await?,
        Progress { done: 0, total: 1 }
    );
    let retry = add(&second, parent, current.record(), 2, retry_title).await?;
    let (left, right) = tokio::join!(
        first.update(
            parent,
            edit(winner.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            }
        ),
        second.update(
            parent,
            edit(retry.record(), 3),
            WorkPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            }
        ),
    );
    assert_eq!(left?.status(), TaskStatus::Done);
    assert_eq!(right?.status(), TaskStatus::Done);
    assert_eq!(
        first.progress(OWNER, parent).await?,
        Progress { done: 2, total: 2 }
    );
    let completed = projects.get(OWNER, project.id()).await?;
    assert_eq!(completed.status(), ProjectStatus::Completed);
    assert_eq!(completed.record().revision(), 5);
    first_pool.close().await;
    second_pool.close().await;
    Ok(())
}
