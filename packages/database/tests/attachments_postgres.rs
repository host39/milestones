//! SQLx migrates a disposable database per test. Attachments here contain metadata only.

mod common;

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use milestones_core::{
    AttachmentFields, AttachmentRepository, AttachmentScope, AttachmentService, AttachmentTarget,
    DomainError, DomainResult, Edit, GoalService, PaginationOptions, ProjectFields, ProjectService,
    Record, WorkFields, WorkParent, WorkScope, WorkService,
};
use milestones_database::repositories::{
    PgAttachmentRepository, PgGoalRepository, PgProjectRepository, PgWorkRepository,
};
use sqlx::{PgPool, query, query_as, query_scalar};
use tokio::time::{sleep, timeout};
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

fn fields(name: &str) -> AttachmentFields {
    AttachmentFields {
        file_name: name.into(),
        media_type: "text/plain".into(),
        byte_size: 0,
    }
}

struct Fixture {
    projects: ProjectService,
    work: WorkService,
    files: AttachmentService,
    task: WorkScope,
    leaf: WorkScope,
}

async fn fixture(pool: &PgPool, owner: Uuid) -> DomainResult<Fixture> {
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool.clone())));
    let files = AttachmentService::new(Arc::new(PgAttachmentRepository::new(pool.clone())));
    let project = projects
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
        .await?;
    let parent = WorkParent::Project(project.id());
    let task = work
        .create(
            parent,
            edit(project.record(), 1),
            None,
            WorkFields {
                title: "Run".into(),
                ..Default::default()
            },
        )
        .await?;
    let steps = WorkParent::Task {
        project_id: project.id(),
        task_id: task.id(),
    };
    let leaf = work
        .create(
            steps,
            edit(task.record(), 2),
            None,
            WorkFields {
                title: "Stretch".into(),
                ..Default::default()
            },
        )
        .await?;
    Ok(Fixture {
        projects,
        work,
        files,
        task: WorkScope {
            parent,
            item_id: task.id(),
        },
        leaf: WorkScope {
            parent: steps,
            item_id: leaf.id(),
        },
    })
}

async fn state(pool: &PgPool, id: Uuid) -> sqlx::Result<(i64, Option<i64>)> {
    query_as("SELECT revision,deleted_at FROM records WHERE id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn goal_files_enforce_owner_type_and_atomic_deletion(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let goals = GoalService::new(Arc::new(PgGoalRepository::new(pool.clone())));
    let goal = goals
        .create(owner, None, at(1), "Garden", Default::default(), 0)
        .await?;
    let foreign = goals
        .create(other, None, at(1), "Race", Default::default(), 0)
        .await?;
    let task = fixture(&pool, owner).await?.task;
    let files = AttachmentService::new(Arc::new(
        PgAttachmentRepository::new(pool.clone()).with_owner_max_bytes(Some(5)),
    ));
    let scope = AttachmentScope::Goal(goal.id());
    let sized = || AttachmentFields {
        byte_size: 5,
        ..fields("plan")
    };
    let file = files.create(owner, scope, None, at(5), sized()).await?;
    assert_eq!(file.target(), AttachmentTarget::Goal(goal.id()));
    assert_eq!(files.get(owner, scope, file.id()).await?, file);
    for id in [foreign.id(), task.item_id] {
        let rejected = query("UPDATE attachments SET goal_id=$1 WHERE id=$2")
            .bind(id)
            .bind(file.id())
            .execute(&pool)
            .await
            .unwrap_err();
        assert!(
            rejected
                .as_database_error()
                .unwrap()
                .is_foreign_key_violation()
        );
        let rejected = files
            .create(
                owner,
                AttachmentScope::Goal(id),
                None,
                at(6),
                fields("empty"),
            )
            .await;
        assert_eq!(rejected.unwrap_err().code(), "ENTITY_NOT_FOUND");
    }
    for sql in [
        "UPDATE attachments SET goal_id=NULL",
        "UPDATE attachments SET project_id=uuidv7()",
        "UPDATE attachments SET work_id=uuidv7(),work_kind='task'",
    ] {
        let rejected = query(sql).execute(&pool).await.unwrap_err();
        assert!(rejected.as_database_error().unwrap().is_check_violation());
    }
    let rejected = files.create(owner, task, None, at(6), sized()).await;
    assert_eq!(rejected.unwrap_err().code(), "ATTACHMENT_QUOTA_EXCEEDED");
    let stale = goals.delete(edit(goal.record(), 4)).await.unwrap_err();
    assert_eq!(stale.code(), "STALE_REVISION");
    assert_eq!(goals.get(owner, goal.id()).await?.record(), goal.record());
    assert_eq!(files.get(owner, scope, file.id()).await?, file);
    let (deleted, racing) = tokio::join!(
        goals.delete(edit(goal.record(), 7)),
        files.create(owner, scope, None, at(6), fields("concurrent"))
    );
    deleted?;
    match racing {
        Ok(item) => assert_eq!(state(&pool, item.id()).await?, (2, Some(7))),
        Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
    }
    assert_eq!(state(&pool, file.id()).await?, (2, Some(7)));
    assert_eq!(
        files
            .list(owner, scope, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    files.create(owner, task, None, at(8), sized()).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn metadata_round_trips_with_live_typed_owner_scope(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let Fixture {
        files, task, leaf, ..
    } = fixture(&pool, owner).await?;
    let id = Uuid::now_v7();
    let max = AttachmentFields {
        file_name: "Plan 🌱.pdf".into(),
        media_type: " application/pdf ".into(),
        byte_size: i64::MAX as u64,
    };
    let file = files
        .create(owner, leaf, Some(id), at(3), max.clone())
        .await?;
    assert_eq!(file.target(), AttachmentTarget::Subtask(leaf.item_id));
    assert_eq!(file.media_type(), "application/pdf");
    assert_eq!(files.get(owner, leaf, id).await?, file);
    assert_eq!(files.update(leaf, edit(file.record(), 4), max).await?, file);
    let page = PaginationOptions::default();
    assert_eq!(files.list(owner, task, page).await?.total, 0);
    assert_eq!(
        files.list(owner, leaf, page).await?.items,
        std::slice::from_ref(&file)
    );
    let wrong_kind = WorkScope {
        item_id: leaf.item_id,
        ..task
    };
    let wrong_parent = WorkScope {
        parent: WorkParent::Task {
            project_id: task.parent.project_id(),
            task_id: Uuid::now_v7(),
        },
        ..leaf
    };
    for (owner, scope) in [
        (other_owner, leaf),
        (owner, wrong_kind),
        (owner, wrong_parent),
    ] {
        assert_eq!(
            files.get(owner, scope, id).await.unwrap_err().code(),
            "ENTITY_NOT_FOUND"
        );
        assert_eq!(
            files.list(owner, scope, page).await.unwrap_err().code(),
            "ENTITY_NOT_FOUND"
        );
        let rejected = files.create(owner, scope, None, at(3), fields("bad")).await;
        assert_eq!(rejected.unwrap_err().code(), "ENTITY_NOT_FOUND");
    }
    for statement in [
        "UPDATE attachments SET byte_size=-1",
        "UPDATE attachments SET work_kind='task'",
        "UPDATE attachments SET project_id=uuidv7()",
        "UPDATE attachments SET file_name='../plan.pdf'",
    ] {
        assert!(
            query(statement).execute(&pool).await.is_err(),
            "{statement}"
        );
    }
    let changed = files
        .update(leaf, edit(file.record(), 4), fields("notes.txt"))
        .await?;
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(files.get(owner, leaf, id).await?, changed);
    assert_eq!(
        files
            .delete(leaf, edit(file.record(), 5))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    files.delete(leaf, edit(changed.record(), 5)).await?;
    assert_eq!(state(&pool, id).await?, (3, Some(5)));
    assert_eq!(files.list(owner, leaf, page).await?.total, 0);
    assert_eq!(
        files
            .create(owner, task, Some(id), at(6), fields("reuse"))
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    assert_eq!(state(&pool, leaf.item_id).await?, (1, None));
    assert_eq!(state(&pool, task.item_id).await?, (2, None));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn task_cascade_rolls_back_on_a_newer_leaf_attachment(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let Fixture {
        files,
        work,
        task,
        leaf,
        ..
    } = fixture(&pool, owner).await?;
    let parent = work.get(owner, task.parent, task.item_id).await?;
    let a = files
        .create(owner, task, None, at(3), fields("training"))
        .await?;
    let b = files
        .create(owner, leaf, None, at(6), fields("warmup"))
        .await?;
    let failed = work.delete(task.parent, edit(parent.record(), 5)).await;
    assert_eq!(failed.unwrap_err().code(), "STALE_REVISION");
    assert_eq!(work.get(owner, task.parent, task.item_id).await?, parent);
    assert_eq!(files.get(owner, task, a.id()).await?, a);
    assert_eq!(files.get(owner, leaf, b.id()).await?, b);
    work.delete(task.parent, edit(parent.record(), 7)).await?;
    for id in [a.id(), b.id(), leaf.item_id] {
        assert_eq!(state(&pool, id).await?, (2, Some(7)));
    }
    assert!(
        files
            .create(owner, task, None, at(8), fields("late"))
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn deleting_a_leaf_then_project_preserves_tombstones_and_unrelated_files(
    pool: PgPool,
) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let Fixture {
        projects,
        work,
        files,
        task,
        leaf,
    } = fixture(&pool, owner).await?;
    let other = fixture(&pool, owner).await?;
    let a = files
        .create(owner, task, None, at(3), fields("training"))
        .await?;
    let b = files
        .create(owner, leaf, None, at(3), fields("warmup"))
        .await?;
    let c = files
        .create(owner, other.task, None, at(3), fields("elsewhere"))
        .await?;
    let step = work.get(owner, leaf.parent, leaf.item_id).await?;
    work.delete(leaf.parent, edit(step.record(), 4)).await?;
    assert_eq!(state(&pool, b.id()).await?, (2, Some(4)));
    assert_eq!(files.get(owner, task, a.id()).await?, a);
    let project = projects.get(owner, task.parent.project_id()).await?;
    projects.delete(edit(project.record(), 5)).await?;
    assert_eq!(state(&pool, a.id()).await?, (2, Some(5)));
    assert_eq!(state(&pool, b.id()).await?, (2, Some(4)));
    assert_eq!(files.get(owner, other.task, c.id()).await?, c);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn concurrent_updates_and_project_deletion_never_leave_orphans(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let Fixture {
        projects,
        files,
        task,
        leaf,
        ..
    } = fixture(&pool, owner).await?;
    let file = files
        .create(owner, task, None, at(3), fields("initial"))
        .await?;
    let change = edit(file.record(), 4);
    let results = tokio::join!(
        files.update(task, change, fields("left")),
        files.update(task, change, fields("right"))
    );
    let (saved, stale) = match results {
        (Ok(saved), Err(error)) | (Err(error), Ok(saved)) => (saved, error),
        other => panic!("expected exactly one winner: {other:?}"),
    };
    assert_eq!(stale.code(), "STALE_REVISION");
    assert_eq!(files.get(owner, task, file.id()).await?, saved);
    let project = projects.get(owner, task.parent.project_id()).await?;
    let (deleted, created) = tokio::join!(
        projects.delete(edit(project.record(), 6)),
        files.create(owner, leaf, None, at(5), fields("late"))
    );
    deleted?;
    assert_eq!(state(&pool, file.id()).await?, (3, Some(6)));
    match created {
        Ok(item) => assert_eq!(state(&pool, item.id()).await?, (2, Some(6))),
        Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn changing_only_the_file_key_invalidates_inflight_edits(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let Fixture { files, task, .. } = fixture(&pool, owner).await?;
    let original = files
        .create(owner, task, None, at(3), fields("original"))
        .await?;
    let repo = PgAttachmentRepository::new(pool.clone());
    let id = original.id();
    let key = Uuid::now_v7();
    query("UPDATE attachments SET file_id=$1 WHERE owner_id=$2 AND id=$3")
        .bind(key)
        .bind(owner)
        .bind(id)
        .execute(&pool)
        .await?;
    let change = edit(original.record(), 4);
    let mut rename = original.clone();
    rename.update(change, fields("wrong"))?;
    let mut delete = original;
    delete.delete(change)?;
    for old in [rename, delete] {
        let error = repo.save(task.into(), change, &old).await.unwrap_err();
        assert_eq!(error.code(), "STALE_REVISION");
        assert_eq!(state(&pool, id).await?, (1, None));
    }
    assert!(repo.get(other, task.into(), id).await?.is_none());
    let current = files.get(owner, task, id).await?;
    assert_eq!(current.file_name(), "original");
    assert_eq!(current.file_id(), key);
    assert_eq!(files.delete(task, change).await?, key);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_quota_serializes_growth_across_projects_only_for_that_owner(
    pool: PgPool,
) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let first = fixture(&pool, owner).await?.task;
    let second = fixture(&pool, owner).await?.leaf;
    let foreign = fixture(&pool, other).await?.task;
    let files = AttachmentService::new(Arc::new(
        PgAttachmentRepository::new(pool.clone()).with_owner_max_bytes(Some(7)),
    ));
    let sized = |byte_size| AttachmentFields {
        byte_size,
        ..fields("notes")
    };
    let mut gate = pool.begin().await?;
    query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"mquo"))
        .bind(owner)
        .execute(&mut *gate)
        .await?;
    // Start both admissions before either can publish. A different owner
    // must still be able to consume its full allowance while the gate is held.
    let release = async {
        loop {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks w WHERE locktype='advisory'
                 AND mode='ExclusiveLock' AND NOT granted
                 AND pg_backend_pid() = ANY(pg_blocking_pids(w.pid))
                 AND EXISTS (SELECT FROM pg_locks held WHERE held.pid=w.pid
                     AND held.locktype='advisory' AND held.granted AND held.mode='ShareLock')",
            )
            .fetch_one(&mut *gate)
            .await?;
            if waiting == 2 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        files.create(other, foreign, None, at(3), sized(7)).await?;
        gate.rollback().await?;
        Ok::<_, milestones_core::BoxError>(())
    };
    let (left, right, released) = timeout(Duration::from_secs(10), async {
        tokio::join!(
            files.create(owner, first, None, at(3), sized(4)),
            files.create(owner, second, None, at(3), sized(4)),
            release
        )
    })
    .await?;
    released?;
    let (scope, winner, rejected) = match (left, right) {
        (Ok(file), Err(err)) => (first, file, err),
        (Err(err), Ok(file)) => (second, file, err),
        result => panic!("expected one winner: {result:?}"),
    };
    assert_eq!(rejected.code(), "ATTACHMENT_QUOTA_EXCEEDED");
    files.create(owner, second, None, at(4), sized(3)).await?;
    files.delete(scope, edit(winner.record(), 5)).await?;
    files.create(owner, first, None, at(6), sized(4)).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn metadata_rejects_paths_controls_and_oversized_lengths(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let row = fixture(&pool, owner).await?;
    let valid = row
        .files
        .create(owner, row.task, None, at(3), fields("report.txt"))
        .await?;
    let bad = [
        ("file_name", fields("../x.txt")),
        ("file_name", fields("C:\\x.txt")),
        ("file_name", fields("n\0ame.txt")),
        (
            "media_type",
            AttachmentFields {
                media_type: "text/\nplain".into(),
                ..fields("report.txt")
            },
        ),
        (
            "byte_size",
            AttachmentFields {
                byte_size: (i64::MAX as u64) + 1,
                ..fields("report.txt")
            },
        ),
    ];
    for (field, fields) in bad {
        let unused_id = Uuid::now_v7();
        let create_error = row
            .files
            .create(owner, row.task, Some(unused_id), at(4), fields.clone())
            .await
            .unwrap_err();
        let update_error = row
            .files
            .update(row.task, edit(valid.record(), 4), fields)
            .await
            .unwrap_err();
        for error in [create_error, update_error] {
            assert!(
                matches!(error, DomainError::Validation { field: Some(name), .. } if name == field)
            );
        }
        assert!(
            !query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM records WHERE id = $1)")
                .bind(unused_id)
                .fetch_one(&pool)
                .await?
        );
    }
    assert_eq!(row.files.get(owner, row.task, valid.id()).await?, valid);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_quota_charges_live_growth_and_releases_cascaded_bytes(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let row = fixture(&pool, owner).await?;
    let other = fixture(&pool, owner).await?;
    let foreign = fixture(&pool, other_owner).await?;
    let limited = |limit| {
        AttachmentService::new(Arc::new(
            PgAttachmentRepository::new(pool.clone()).with_owner_max_bytes(Some(limit)),
        ))
    };
    let files = limited(5);
    let sized = |byte_size| AttachmentFields {
        byte_size,
        ..fields("report")
    };
    let first = files.create(owner, row.leaf, None, at(3), sized(3)).await?;
    files
        .create(other_owner, foreign.task, None, at(3), sized(5))
        .await?;
    let second = files
        .create(owner, other.task, None, at(4), sized(2))
        .await?;
    let rejected = files
        .update(other.task, edit(second.record(), 5), sized(3))
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), "ATTACHMENT_QUOTA_EXCEEDED");
    assert_eq!(files.get(owner, other.task, second.id()).await?, second);
    let reduced_limit = limited(2);
    let renamed = reduced_limit
        .rename(row.leaf, edit(first.record(), 5), "renamed".into())
        .await?;
    reduced_limit
        .update(row.leaf, edit(renamed.record(), 6), sized(2))
        .await?;
    let rejected = files
        .create(owner, other.leaf, None, at(7), sized(2))
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), "ATTACHMENT_QUOTA_EXCEEDED");
    let task = row
        .work
        .get(owner, row.task.parent, row.task.item_id)
        .await?;
    row.work
        .delete(row.task.parent, edit(task.record(), 8))
        .await?;
    files
        .create(owner, other.leaf, None, at(9), sized(3))
        .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_quota_fails_closed_on_existing_sum_overflow(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let row = fixture(&pool, owner).await?;
    for byte_size in [i64::MAX as u64, 1] {
        row.files
            .create(
                owner,
                row.task,
                None,
                at(3),
                AttachmentFields {
                    byte_size,
                    ..fields("old")
                },
            )
            .await?;
    }
    let files = AttachmentService::new(Arc::new(
        PgAttachmentRepository::new(pool.clone()).with_owner_max_bytes(Some(5)),
    ));
    let rejected = files
        .create(
            owner,
            row.task,
            None,
            at(4),
            AttachmentFields {
                byte_size: 1,
                ..fields("new")
            },
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), "INTERNAL_ERROR");
    assert_eq!(
        query_scalar::<_, i64>("SELECT COUNT(*) FROM attachments")
            .fetch_one(&pool)
            .await?,
        2
    );
    Ok(())
}
