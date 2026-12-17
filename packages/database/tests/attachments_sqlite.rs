use std::path::PathBuf;
use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentRepository, AttachmentService, AttachmentTarget,
    DomainError, DomainResult, Edit, GoalService, PaginationOptions, ProjectFields, ProjectService,
    Record, WorkFields, WorkParent, WorkScope, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    SqliteAttachmentRepository, SqliteGoalRepository, SqliteProjectRepository, SqliteWorkRepository,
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

fn file(file_name: &str) -> AttachmentFields {
    AttachmentFields {
        file_name: file_name.into(),
        media_type: "text/plain".into(),
        byte_size: 0,
    }
}

struct Services {
    projects: ProjectService,
    work: WorkService,
    attachments: AttachmentService,
}

impl Services {
    fn new(pool: &SqlitePool) -> Self {
        Self {
            projects: ProjectService::new(
                Arc::new(SqliteProjectRepository::new(pool.clone())),
                Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
                    pool.clone(),
                )))),
            ),
            work: WorkService::new(Arc::new(SqliteWorkRepository::new(pool.clone()))),
            attachments: AttachmentService::new(Arc::new(SqliteAttachmentRepository::new(
                pool.clone(),
            ))),
        }
    }

    async fn hierarchy(&self, owner: Uuid) -> DomainResult<Hierarchy> {
        let project = self
            .projects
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
            .await?;
        let project_id = project.id();
        let task = self
            .work
            .create(
                WorkParent::Project(project_id),
                edit(project.record(), 1),
                None,
                WorkFields {
                    title: "Exercise".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        let leaf_parent = WorkParent::Task {
            project_id,
            task_id: task.id(),
        };
        let leaf = self
            .work
            .create(
                leaf_parent,
                edit(task.record(), 2),
                None,
                WorkFields {
                    title: "Warm up".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        Ok(Hierarchy {
            project_id,
            task: WorkScope {
                parent: WorkParent::Project(project_id),
                item_id: task.id(),
            },
            leaf: WorkScope {
                parent: leaf_parent,
                item_id: leaf.id(),
            },
        })
    }

    async fn attach(&self, scope: WorkScope, file_name: &str) -> DomainResult<Attachment> {
        self.attachments
            .create(OWNER, scope, None, at(3), file(file_name))
            .await
    }

    async fn delete_work(&self, scope: WorkScope, time: i64) -> DomainResult<()> {
        let item = self.work.get(OWNER, scope.parent, scope.item_id).await?;
        self.work
            .delete(scope.parent, edit(item.record(), time))
            .await
    }
}

#[derive(Clone, Copy)]
struct Hierarchy {
    project_id: Uuid,
    task: WorkScope,
    leaf: WorkScope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::FromRow)]
struct Lifecycle {
    revision: i64,
    updated_at: i64,
    deleted_at: Option<i64>,
}

async fn lifecycle(pool: &SqlitePool, id: Uuid) -> Result<Option<Lifecycle>, sqlx::Error> {
    query_as("SELECT revision, updated_at, deleted_at FROM records WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[tokio::test]
async fn sqlite_attachment_crud_is_scoped_and_keeps_parent_revisions_unchanged() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let row = service.hierarchy(OWNER).await?;
    let other = service.hierarchy(OWNER).await?;
    let foreign = service.hierarchy(OTHER_OWNER).await?;
    let task_before = lifecycle(&pool, row.task.item_id).await?;
    let project_before = lifecycle(&pool, row.project_id).await?;
    let leaf_before = lifecycle(&pool, row.leaf.item_id).await?;
    let earlier_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0031);
    let later_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0032);
    let rich = AttachmentFields {
        file_name: "Plan 📋.pdf".into(),
        media_type: " application/pdf ".into(),
        byte_size: i64::MAX as u64,
    };
    let original = service
        .attachments
        .create(OWNER, row.task, Some(later_id), at(3), rich.clone())
        .await?;
    service
        .attachments
        .create(
            OWNER,
            row.task,
            Some(earlier_id),
            at(4),
            file("Short notes.txt"),
        )
        .await?;
    let leaf = service.attach(row.leaf, "Steps.txt").await?;
    let stored = service.attachments.get(OWNER, row.task, later_id).await?;
    assert_eq!(stored, original);
    assert_eq!(stored.target(), AttachmentTarget::Task(row.task.item_id));
    assert_eq!(stored.file_name(), "Plan 📋.pdf");
    assert_eq!(stored.media_type(), "application/pdf");
    assert_eq!(stored.byte_size(), i64::MAX as u64);
    assert_eq!(stored.record().created_at(), at(3));
    assert_eq!(leaf.target(), AttachmentTarget::Subtask(row.leaf.item_id));
    assert_eq!(leaf.byte_size(), 0);

    let page = service
        .attachments
        .list(
            OWNER,
            row.task,
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!(page.total, 2);
    assert_eq!(page.items.as_slice(), std::slice::from_ref(&stored));
    let leaf_page = service
        .attachments
        .list(OWNER, row.leaf, PaginationOptions::default())
        .await?;
    assert_eq!(leaf_page.total, 1);
    assert_eq!(leaf_page.items, [leaf]);
    for (owner, scope) in [
        (OTHER_OWNER, row.task),
        (OWNER, row.leaf),
        (OWNER, other.task),
        (OWNER, foreign.task),
    ] {
        assert_eq!(
            service
                .attachments
                .get(owner, scope, later_id)
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
    }
    assert_eq!(
        service
            .attachments
            .list(OTHER_OWNER, row.task, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let wrong_kind = WorkScope {
        parent: row.task.parent,
        item_id: row.leaf.item_id,
    };
    let wrong_parent = WorkScope {
        parent: other.leaf.parent,
        item_id: row.leaf.item_id,
    };
    for scope in [foreign.task, wrong_kind, wrong_parent] {
        assert_eq!(
            service
                .attach(scope, "Wrong scope.txt")
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
    }

    let no_op = service
        .attachments
        .update(row.task, edit(stored.record(), 5), rich)
        .await?;
    assert_eq!(no_op.record(), stored.record());
    let edited = service
        .attachments
        .update(
            row.task,
            edit(stored.record(), 6),
            file("Updated notes.txt"),
        )
        .await?;
    assert_eq!(edited.record().revision(), 2);
    assert_eq!(edited.record().updated_at(), at(6));
    assert_eq!(
        service.attachments.get(OWNER, row.task, later_id).await?,
        edited
    );
    assert_eq!(
        service
            .attachments
            .update(
                row.task,
                edit(stored.record(), 7),
                file("Updated notes.txt")
            )
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert!(
        service
            .attachments
            .delete(row.leaf, edit(edited.record(), 7))
            .await
            .is_err()
    );
    service
        .attachments
        .delete(row.task, edit(edited.record(), 7))
        .await?;
    assert!(
        service
            .attachments
            .get(OWNER, row.task, later_id)
            .await
            .is_err()
    );
    assert_eq!(
        service
            .attachments
            .list(OWNER, row.task, PaginationOptions::default())
            .await?
            .total,
        1
    );
    assert_eq!(
        lifecycle(&pool, later_id).await?,
        Some(Lifecycle {
            revision: 3,
            updated_at: 7,
            deleted_at: Some(7)
        })
    );
    assert_eq!(lifecycle(&pool, row.task.item_id).await?, task_before);
    assert_eq!(lifecycle(&pool, row.leaf.item_id).await?, leaf_before);
    assert_eq!(lifecycle(&pool, row.project_id).await?, project_before);
    Ok(())
}

#[tokio::test]
async fn sqlite_attachment_metadata_rejects_paths_control_characters_and_oversized_integers()
-> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let row = service.hierarchy(OWNER).await?;
    let valid = service.attach(row.task, "report.txt").await?;
    let bad = [
        ("file_name", file("../x.txt")),
        ("file_name", file("C:\\x.txt")),
        ("file_name", file("n\0ame.txt")),
        (
            "media_type",
            AttachmentFields {
                media_type: "text/\nplain".into(),
                ..file("report.txt")
            },
        ),
        (
            "byte_size",
            AttachmentFields {
                byte_size: (i64::MAX as u64) + 1,
                ..file("report.txt")
            },
        ),
    ];
    for (field, fields) in bad {
        let unused_id = Uuid::now_v7();
        let create_error = service
            .attachments
            .create(OWNER, row.task, Some(unused_id), at(4), fields.clone())
            .await
            .unwrap_err();
        let update_error = service
            .attachments
            .update(row.task, edit(valid.record(), 4), fields)
            .await
            .unwrap_err();
        for error in [create_error, update_error] {
            assert!(
                matches!(error, DomainError::Validation { field: Some(name), .. } if name == field)
            );
        }
        assert_eq!(lifecycle(&pool, unused_id).await?, None);
    }
    assert_eq!(
        service.attachments.get(OWNER, row.task, valid.id()).await?,
        valid
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_hierarchy_deletions_tombstone_only_live_attachments_in_their_scope() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let subtask_case = service.hierarchy(OWNER).await?;
    let task_case = service.hierarchy(OWNER).await?;
    let project_case = service.hierarchy(OWNER).await?;
    let subtask_file = service.attach(subtask_case.leaf, "Warm up.txt").await?;
    let parent_file = service.attach(subtask_case.task, "Parent.txt").await?;
    let task_file = service.attach(task_case.task, "Exercise.txt").await?;
    let task_child_file = service.attach(task_case.leaf, "Steps.txt").await?;
    let project_task_file = service
        .attach(project_case.task, "Project task.txt")
        .await?;
    let project_leaf_file = service
        .attach(project_case.leaf, "Project leaf.txt")
        .await?;
    let old = service
        .attach(project_case.leaf, "Already deleted.txt")
        .await?;
    service
        .attachments
        .delete(project_case.leaf, edit(old.record(), 4))
        .await?;
    let before = lifecycle(&pool, old.id()).await?;

    service.delete_work(subtask_case.leaf, 5).await?;
    service.delete_work(task_case.task, 6).await?;
    let project = service.projects.get(OWNER, project_case.project_id).await?;
    service.projects.delete(edit(project.record(), 7)).await?;

    for (attachment, deletion_time) in [
        (subtask_file, 5),
        (task_file, 6),
        (task_child_file, 6),
        (project_task_file, 7),
        (project_leaf_file, 7),
    ] {
        assert_eq!(
            lifecycle(&pool, attachment.id()).await?,
            Some(Lifecycle {
                revision: 2,
                updated_at: deletion_time,
                deleted_at: Some(deletion_time)
            })
        );
    }
    assert_eq!(lifecycle(&pool, old.id()).await?, before);
    assert_eq!(
        service
            .attachments
            .get(OWNER, subtask_case.task, parent_file.id())
            .await?,
        parent_file
    );
    assert!(
        service
            .attachments
            .list(OWNER, subtask_case.leaf, PaginationOptions::default())
            .await
            .is_err()
    );
    assert!(
        service
            .attachments
            .list(OWNER, task_case.task, PaginationOptions::default())
            .await
            .is_err()
    );
    assert!(
        service
            .attachments
            .list(OWNER, project_case.leaf, PaginationOptions::default())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_attachment_cascade_failure_rolls_back_each_kind_of_parent_deletion() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let row = service.hierarchy(OWNER).await?;
    let safe = service.attach(row.leaf, "Safe.txt").await?;
    let blocked = service.attach(row.leaf, "Blocked.txt").await?;
    let project_before = service.projects.get(OWNER, row.project_id).await?;
    let task_before = service
        .work
        .get(OWNER, row.task.parent, row.task.item_id)
        .await?;
    let leaf_before = service
        .work
        .get(OWNER, row.leaf.parent, row.leaf.item_id)
        .await?;

    for (revision, updated_at) in [(i64::MAX, 3), (1, 30)] {
        query("UPDATE records SET revision = ?, updated_at = ? WHERE id = ?")
            .bind(revision)
            .bind(updated_at)
            .bind(blocked.id())
            .execute(&pool)
            .await?;
        let blocked_before = lifecycle(&pool, blocked.id()).await?;
        for result in [
            service.delete_work(row.leaf, 10).await,
            service.delete_work(row.task, 10).await,
            service
                .projects
                .delete(edit(project_before.record(), 10))
                .await,
        ] {
            assert_eq!(result.unwrap_err().code(), "STALE_REVISION");
        }
        assert_eq!(
            service.projects.get(OWNER, row.project_id).await?,
            project_before
        );
        assert_eq!(
            service
                .work
                .get(OWNER, row.task.parent, row.task.item_id)
                .await?,
            task_before
        );
        assert_eq!(
            service
                .work
                .get(OWNER, row.leaf.parent, row.leaf.item_id)
                .await?,
            leaf_before
        );
        assert_eq!(
            service.attachments.get(OWNER, row.leaf, safe.id()).await?,
            safe
        );
        assert_eq!(lifecycle(&pool, blocked.id()).await?, blocked_before);
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_attachment_connections_serialize_cas_and_parent_deletion() -> TestResult {
    let path = std::env::temp_dir().join(format!("milestones-attachment-cas-{}", Uuid::now_v7()));
    std::fs::create_dir(&path)?;
    let directory = TestDirectory(path);
    let options = SqliteConnectOptions::new().filename(directory.0.join("attachments.sqlite"));
    let first_pool = connect(options.clone().create_if_missing(true)).await?;
    SQLITE_MIGRATOR.run(&first_pool).await?;
    let second_pool = connect(options).await?;
    let first = Services::new(&first_pool);
    let second = Services::new(&second_pool);
    let row = first.hierarchy(OWNER).await?;
    let original = first.attach(row.leaf, "Draft.txt").await?;
    let from_second = second
        .attachments
        .get(OWNER, row.leaf, original.id())
        .await?;
    let (left, right) = tokio::join!(
        first
            .attachments
            .update(row.leaf, edit(original.record(), 4), file("Left.txt")),
        second
            .attachments
            .update(row.leaf, edit(from_second.record(), 4), file("Right.txt")),
    );
    let (winner, rejected) = match (left, right) {
        (Ok(winner), Err(error)) | (Err(error), Ok(winner)) => (winner, error),
        results => panic!("exactly one metadata update should win: {results:?}"),
    };
    assert_eq!(rejected.code(), "STALE_REVISION");
    assert_eq!(
        first
            .attachments
            .get(OWNER, row.leaf, original.id())
            .await?,
        winner
    );

    let racing_id = Uuid::now_v7();
    let (deletion, creation) = tokio::join!(
        first.delete_work(row.leaf, 10),
        second.attachments.create(
            OWNER,
            row.leaf,
            Some(racing_id),
            at(9),
            file("Concurrent.txt")
        ),
    );
    deletion?;
    match creation {
        Ok(_) => assert_eq!(
            lifecycle(&first_pool, racing_id).await?,
            Some(Lifecycle {
                revision: 2,
                updated_at: 10,
                deleted_at: Some(10)
            })
        ),
        Err(error) => {
            assert_eq!(error.code(), "ENTITY_NOT_FOUND");
            assert_eq!(lifecycle(&first_pool, racing_id).await?, None);
        }
    }
    assert_eq!(
        lifecycle(&first_pool, original.id()).await?,
        Some(Lifecycle {
            revision: 3,
            updated_at: 10,
            deleted_at: Some(10)
        })
    );
    assert!(
        first
            .attachments
            .list(OWNER, row.leaf, PaginationOptions::default())
            .await
            .is_err()
    );
    first_pool.close().await;
    second_pool.close().await;
    Ok(())
}

#[tokio::test]
async fn sqlite_attachment_saves_check_the_exact_file_read() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let scope = service.hierarchy(OWNER).await?.leaf;
    let original = service.attach(scope, "first.txt").await?;
    let id = original.id();
    assert_eq!(original.file_id(), id);
    let next = Uuid::now_v7();
    query("UPDATE attachments SET file_id = ? WHERE owner_id = ? AND id = ?")
        .bind(next)
        .bind(OWNER)
        .bind(id)
        .execute(&pool)
        .await?;
    let repo = SqliteAttachmentRepository::new(pool.clone());
    let change = edit(original.record(), 4);
    let mut renamed = original.clone();
    renamed.update(change, file("stale.txt"))?;
    let mut deleted = original;
    deleted.delete(change)?;
    for stale in [renamed, deleted] {
        assert_eq!(
            repo.save(scope, change, &stale).await.unwrap_err().code(),
            "STALE_REVISION"
        );
        let current = service.attachments.get(OWNER, scope, id).await?;
        assert_eq!(current.record().revision(), 1);
        assert_eq!(current.file_name(), "first.txt");
        assert_eq!(current.file_id(), next);
    }
    assert!(repo.get(OTHER_OWNER, scope, id).await?.is_none());
    let current = service
        .attachments
        .rename(scope, change, "new.txt".into())
        .await?;
    assert_eq!(current.file_id(), next);
    assert_eq!(
        service
            .attachments
            .delete(scope, edit(current.record(), 5))
            .await?,
        next
    );
    Ok(())
}

#[tokio::test]
async fn owner_quota_charges_live_growth_and_releases_cascaded_bytes() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let row = service.hierarchy(OWNER).await?;
    let other = service.hierarchy(OWNER).await?;
    let foreign = service.hierarchy(OTHER_OWNER).await?;
    let limited = |limit| {
        AttachmentService::new(Arc::new(
            SqliteAttachmentRepository::new(pool.clone()).with_owner_max_bytes(Some(limit)),
        ))
    };
    let files = limited(5);
    let sized = |byte_size| AttachmentFields {
        byte_size,
        ..file("report")
    };
    let first = files.create(OWNER, row.leaf, None, at(3), sized(3)).await?;
    files
        .create(OTHER_OWNER, foreign.task, None, at(3), sized(5))
        .await?;
    let second = files
        .create(OWNER, other.task, None, at(4), sized(2))
        .await?;
    let rejected = files
        .update(other.task, edit(second.record(), 5), sized(3))
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), "ATTACHMENT_QUOTA_EXCEEDED");
    assert_eq!(files.get(OWNER, other.task, second.id()).await?, second);
    let reduced_limit = limited(2);
    let renamed = reduced_limit
        .rename(row.leaf, edit(first.record(), 5), "renamed".into())
        .await?;
    reduced_limit
        .update(row.leaf, edit(renamed.record(), 6), sized(2))
        .await?;
    let rejected = files
        .create(OWNER, other.leaf, None, at(7), sized(2))
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), "ATTACHMENT_QUOTA_EXCEEDED");
    service.delete_work(row.task, 8).await?;
    files
        .create(OWNER, other.leaf, None, at(9), sized(3))
        .await?;
    Ok(())
}

#[tokio::test]
async fn owner_quota_fails_closed_on_existing_sum_overflow() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let row = service.hierarchy(OWNER).await?;
    for byte_size in [i64::MAX as u64, 1] {
        service
            .attachments
            .create(
                OWNER,
                row.task,
                None,
                at(3),
                AttachmentFields {
                    byte_size,
                    ..file("old")
                },
            )
            .await?;
    }
    let files = AttachmentService::new(Arc::new(
        SqliteAttachmentRepository::new(pool.clone()).with_owner_max_bytes(Some(5)),
    ));
    let rejected = files
        .create(
            OWNER,
            row.task,
            None,
            at(4),
            AttachmentFields {
                byte_size: 1,
                ..file("new")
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
