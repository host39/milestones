use std::path::PathBuf;
use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, GoalService, Label, LabelAssignment, LabelFields, LabelPatch, LabelScope,
    LabelService, PaginationOptions, ProjectFields, ProjectService, Record, WorkFields, WorkParent,
    WorkScope, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    SqliteGoalRepository, SqliteLabelRepository, SqliteProjectRepository, SqliteWorkRepository,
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

fn rename(name: &str) -> LabelPatch {
    LabelPatch {
        name: Some(name.into()),
        ..LabelPatch::default()
    }
}

fn fields(name: &str) -> LabelFields {
    LabelFields {
        name: name.into(),
        ..LabelFields::default()
    }
}

struct Services {
    projects: ProjectService,
    work: WorkService,
    labels: LabelService,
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
            labels: LabelService::new(Arc::new(SqliteLabelRepository::new(pool.clone()))),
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
        let id = project.id();
        let tasks = WorkParent::Project(id);
        let task = self
            .work
            .create(
                tasks,
                edit(project.record(), 1),
                None,
                WorkFields {
                    title: "Exercise".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        let leaves = WorkParent::Task {
            project_id: id,
            task_id: task.id(),
        };
        let leaf = self
            .work
            .create(
                leaves,
                edit(task.record(), 2),
                None,
                WorkFields {
                    title: "Warm up".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        Ok(Hierarchy {
            id,
            task: WorkScope {
                parent: tasks,
                item_id: task.id(),
            },
            leaf: WorkScope {
                parent: leaves,
                item_id: leaf.id(),
            },
        })
    }

    async fn new_label(&self, scope: LabelScope, name: &str) -> DomainResult<Label> {
        self.labels
            .create(OWNER, scope, None, at(3), fields(name))
            .await
    }

    async fn assign(&self, scope: WorkScope, label: &Label) -> DomainResult<LabelAssignment> {
        self.labels
            .assign(OWNER, scope, label.id(), None, at(4))
            .await
    }

    async fn delete_work(&self, scope: WorkScope, time: i64) -> DomainResult<()> {
        let item = self.work.get(OWNER, scope.parent, scope.item_id).await?;
        self.work
            .delete(scope.parent, edit(item.record(), time))
            .await
    }

    async fn delete_project(&self, id: Uuid, time: i64) -> DomainResult<()> {
        let project = self.projects.get(OWNER, id).await?;
        self.projects.delete(edit(project.record(), time)).await
    }
}

#[derive(Clone, Copy)]
struct Hierarchy {
    id: Uuid,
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

async fn active(pool: &SqlitePool, id: Uuid) -> Result<bool, sqlx::Error> {
    query_scalar("SELECT active FROM label_assignments WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
}

#[tokio::test]
async fn sqlite_labels_scope_visibility_and_edits_to_the_owner_and_live_project() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let first = service.hierarchy(OWNER).await?;
    let second = service.hierarchy(OWNER).await?;
    let foreign = service.hierarchy(OTHER_OWNER).await?;
    let own_scope = LabelScope::Project(first.id);
    let foreign_scope = LabelScope::Project(foreign.id);
    let rich = LabelFields {
        name: "  Training 🏃  ".into(),
        color: [0, 128, 255],
        description: "**Exercise**\nWarm up first.".into(),
    };
    let early = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0101);
    let late = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0102);
    let scoped = service
        .labels
        .create(OWNER, own_scope, Some(late), at(3), rich.clone())
        .await?;
    let shared = service
        .labels
        .create(
            OWNER,
            LabelScope::Shared,
            Some(early),
            at(3),
            fields("Shared"),
        )
        .await?;
    service
        .new_label(LabelScope::Project(second.id), "Other project")
        .await?;
    service
        .labels
        .create(
            OTHER_OWNER,
            LabelScope::Shared,
            None,
            at(3),
            fields("Foreign shared"),
        )
        .await?;

    let label = service.labels.get(OWNER, scoped.id()).await?;
    assert_eq!(label.scope(), own_scope);
    assert_eq!(label.name(), "Training 🏃");
    assert_eq!(label.color(), rich.color);
    assert_eq!(label.description(), rich.description);
    assert_eq!(label.record(), scoped.record());
    assert_eq!(
        service
            .labels
            .get(OTHER_OWNER, scoped.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        service
            .labels
            .list(OWNER, foreign_scope, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        service
            .labels
            .available(OWNER, foreign.id, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        service
            .new_label(foreign_scope, "Wrong owner")
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let shared_page = service
        .labels
        .list(OWNER, LabelScope::Shared, PaginationOptions::default())
        .await?;
    let scoped_page = service
        .labels
        .list(OWNER, own_scope, PaginationOptions::default())
        .await?;
    assert_eq!((shared_page.total, scoped_page.total), (1, 1));
    assert_eq!(shared_page.items[0].id(), shared.id());
    assert_eq!(scoped_page.items[0].id(), scoped.id());
    let available = service
        .labels
        .available(
            OWNER,
            first.id,
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!(available.total, 2);
    assert_eq!(available.items[0].id(), scoped.id());

    let unchanged = service
        .labels
        .update(
            edit(scoped.record(), 4),
            LabelPatch {
                name: Some(rich.name),
                color: Some(rich.color),
                description: Some(rich.description),
            },
        )
        .await?;
    assert_eq!(unchanged.record(), scoped.record());
    let changed = service
        .labels
        .update(edit(scoped.record(), 5), rename("New"))
        .await?;
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(changed.scope(), own_scope);
    assert_eq!(changed.color(), scoped.color());
    assert_eq!(changed.description(), scoped.description());
    assert_eq!(service.labels.get(OWNER, scoped.id()).await?.name(), "New");
    assert_eq!(
        service
            .labels
            .update(edit(scoped.record(), 6), rename("New"))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert!(service.new_label(own_scope, "  ").await.is_err());
    assert!(service.new_label(own_scope, "Bad\0name").await.is_err());
    let invalid_description = LabelPatch {
        description: Some("Embedded\0null".into()),
        ..LabelPatch::default()
    };
    assert!(
        service
            .labels
            .update(edit(changed.record(), 6), invalid_description)
            .await
            .is_err()
    );
    assert_eq!(
        service.labels.get(OWNER, scoped.id()).await?.record(),
        changed.record()
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_labels_reassign_with_a_new_id_and_keep_only_one_live_assignment() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let first = service.hierarchy(OWNER).await?;
    let other = service.hierarchy(OWNER).await?;
    let foreign = service.hierarchy(OTHER_OWNER).await?;
    let scoped = service
        .new_label(LabelScope::Project(first.id), "Running")
        .await?;
    let shared = service.new_label(LabelScope::Shared, "Outside").await?;
    let foreign_label = service
        .labels
        .create(
            OTHER_OWNER,
            LabelScope::Shared,
            None,
            at(3),
            fields("Private"),
        )
        .await?;
    let work_before = lifecycle(&pool, first.task.item_id).await?;
    let link = service.assign(first.task, &scoped).await?;
    let leaf = service.assign(first.leaf, &shared).await?;
    assert_eq!(link.label_id(), scoped.id());
    assert_eq!(link.scope(), first.task);
    assert_eq!(leaf.scope(), first.leaf);
    assert_eq!(
        service
            .assign(first.task, &scoped)
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ASSIGNMENT"
    );
    assert_eq!(
        service
            .assign(other.task, &scoped)
            .await
            .unwrap_err()
            .code(),
        "LABEL_SCOPE"
    );
    assert_eq!(
        service
            .assign(first.task, &foreign_label)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        service
            .assign(foreign.task, &shared)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let forged_path = WorkScope {
        parent: other.leaf.parent,
        item_id: first.leaf.item_id,
    };
    assert_eq!(
        service
            .assign(forged_path, &shared)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        service
            .labels
            .assignments(OTHER_OWNER, first.task, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );

    let mut transaction = pool.begin().await?;
    let duplicate = Uuid::now_v7();
    query(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
         VALUES (?, ?, 'label_assignment', 4, 4)",
    )
    .bind(duplicate)
    .bind(OWNER)
    .execute(&mut *transaction)
    .await?;
    let duplicate_error = query(
        "INSERT INTO label_assignments (id, owner_id, project_id, work_id, work_kind, label_id)
         VALUES (?, ?, ?, ?, 'task', ?)",
    )
    .bind(duplicate)
    .bind(OWNER)
    .bind(first.id)
    .bind(first.task.item_id)
    .bind(scoped.id())
    .execute(&mut *transaction)
    .await
    .unwrap_err();
    assert!(
        duplicate_error
            .as_database_error()
            .is_some_and(|error| error.is_unique_violation())
    );
    transaction.rollback().await?;
    assert_eq!(lifecycle(&pool, duplicate).await?, None);

    let stale = Edit {
        expected_revision: 2,
        ..edit(link.record(), 5)
    };
    assert_eq!(
        service
            .labels
            .unassign(first.task, stale)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert!(
        service
            .labels
            .unassign(first.leaf, edit(link.record(), 5))
            .await
            .is_err()
    );
    assert!(active(&pool, link.id()).await?);
    service
        .labels
        .unassign(first.task, edit(link.record(), 6))
        .await?;
    assert!(!active(&pool, link.id()).await?);
    assert_eq!(
        lifecycle(&pool, link.id()).await?,
        Some(Lifecycle {
            revision: 2,
            updated_at: 6,
            deleted_at: Some(6)
        })
    );
    assert_eq!(
        service
            .labels
            .assignments(OWNER, first.task, PaginationOptions::default())
            .await?
            .total,
        0
    );
    assert_eq!(
        service
            .labels
            .assign(OWNER, first.task, scoped.id(), Some(link.id()), at(7))
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    let next = service
        .labels
        .assign(OWNER, first.task, scoped.id(), None, at(7))
        .await?;
    assert_ne!(next.id(), link.id());
    assert_eq!(
        service
            .labels
            .assignments(OWNER, first.task, PaginationOptions::default())
            .await?
            .items[0]
            .id(),
        next.id()
    );
    assert_eq!(
        service
            .labels
            .assignments(OWNER, first.leaf, PaginationOptions::default())
            .await?
            .items[0]
            .id(),
        leaf.id()
    );
    assert_eq!(lifecycle(&pool, first.task.item_id).await?, work_before);
    assert_eq!(
        service.labels.get(OWNER, scoped.id()).await?.record(),
        scoped.record()
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_label_cascades_preserve_shared_assignments_outside_deleted_work() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let first = service.hierarchy(OWNER).await?;
    let second = service.hierarchy(OWNER).await?;
    let shared = service.new_label(LabelScope::Shared, "Shared").await?;
    let across = service
        .new_label(LabelScope::Shared, "Remove across projects")
        .await?;
    let local = service
        .new_label(LabelScope::Project(first.id), "First project")
        .await?;
    let leaf = service.assign(first.leaf, &shared).await?;
    let task = service.assign(first.task, &shared).await?;
    let other_project = service.assign(second.task, &shared).await?;
    let local_link = service.assign(first.task, &local).await?;
    let across_first = service.assign(first.task, &across).await?;
    let across_second = service.assign(second.leaf, &across).await?;
    let first_project = service.projects.get(OWNER, first.id).await?;
    let last_work = service
        .work
        .create(
            first.task.parent,
            edit(first_project.record(), 3),
            None,
            WorkFields {
                title: "Cool down".into(),
                ..WorkFields::default()
            },
        )
        .await?;
    let last_scope = WorkScope {
        parent: first.task.parent,
        item_id: last_work.id(),
    };
    let project_shared = service.assign(last_scope, &shared).await?;
    let project_local = service.assign(last_scope, &local).await?;

    service.labels.delete(edit(across.record(), 5)).await?;
    for id in [across_first.id(), across_second.id()] {
        assert_eq!(lifecycle(&pool, id).await?.unwrap().deleted_at, Some(5));
        assert!(!active(&pool, id).await?);
    }
    service.delete_work(first.leaf, 6).await?;
    assert_eq!(
        lifecycle(&pool, leaf.id()).await?.unwrap().deleted_at,
        Some(6)
    );
    assert!(active(&pool, task.id()).await?);
    service.delete_work(first.task, 7).await?;
    for id in [task.id(), local_link.id()] {
        assert_eq!(lifecycle(&pool, id).await?.unwrap().deleted_at, Some(7));
    }
    assert_eq!(
        lifecycle(&pool, local.id()).await?.unwrap().deleted_at,
        None
    );
    service.delete_project(first.id, 8).await?;
    assert_eq!(
        lifecycle(&pool, local.id()).await?.unwrap().deleted_at,
        Some(8)
    );
    for id in [project_shared.id(), project_local.id()] {
        assert_eq!(lifecycle(&pool, id).await?.unwrap().deleted_at, Some(8));
        assert!(!active(&pool, id).await?);
    }
    assert_eq!(
        lifecycle(&pool, across_first.id())
            .await?
            .unwrap()
            .deleted_at,
        Some(5)
    );
    assert_eq!(
        service.labels.get(OWNER, shared.id()).await?.record(),
        shared.record()
    );
    assert!(active(&pool, other_project.id()).await?);
    assert_eq!(
        service
            .labels
            .assignments(OWNER, second.task, PaginationOptions::default())
            .await?
            .items[0]
            .id(),
        other_project.id()
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_label_cascade_failure_rolls_back_labels_and_hierarchy_writes() -> TestResult {
    let pool = database().await?;
    let service = Services::new(&pool);
    let row = service.hierarchy(OWNER).await?;
    let other = service.hierarchy(OWNER).await?;
    let scoped = service
        .new_label(LabelScope::Project(row.id), "Local")
        .await?;
    let shared = service.new_label(LabelScope::Shared, "Shared").await?;
    let safe = service.assign(row.leaf, &scoped).await?;
    let blocked = service.assign(row.leaf, &shared).await?;
    let elsewhere = service.assign(other.task, &shared).await?;
    let project_before = service.projects.get(OWNER, row.id).await?;
    let task_before = service
        .work
        .get(OWNER, row.task.parent, row.task.item_id)
        .await?;
    let leaf_before = service
        .work
        .get(OWNER, row.leaf.parent, row.leaf.item_id)
        .await?;
    let safe_before = lifecycle(&pool, safe.id()).await?;
    let elsewhere_before = lifecycle(&pool, elsewhere.id()).await?;

    for (revision, updated_at) in [(i64::MAX, 4), (1, 30)] {
        query("UPDATE records SET revision = ?, updated_at = ? WHERE id = ?")
            .bind(revision)
            .bind(updated_at)
            .bind(blocked.id())
            .execute(&pool)
            .await?;
        let before = lifecycle(&pool, blocked.id()).await?;
        for result in [
            service.labels.delete(edit(shared.record(), 10)).await,
            service.delete_work(row.leaf, 10).await,
            service.delete_work(row.task, 10).await,
            service.delete_project(row.id, 10).await,
        ] {
            assert_eq!(result.unwrap_err().code(), "STALE_REVISION");
        }
        assert_eq!(service.projects.get(OWNER, row.id).await?, project_before);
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
            service.labels.get(OWNER, scoped.id()).await?.record(),
            scoped.record()
        );
        assert_eq!(
            service.labels.get(OWNER, shared.id()).await?.record(),
            shared.record()
        );
        assert_eq!(lifecycle(&pool, safe.id()).await?, safe_before);
        assert_eq!(lifecycle(&pool, blocked.id()).await?, before);
        assert_eq!(lifecycle(&pool, elsewhere.id()).await?, elsewhere_before);
        assert!(active(&pool, safe.id()).await?);
        assert!(active(&pool, blocked.id()).await?);
        assert!(active(&pool, elsewhere.id()).await?);
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_label_connections_serialize_duplicate_assignments_and_edits() -> TestResult {
    let path = std::env::temp_dir().join(format!("milestones-label-cas-{}", Uuid::now_v7()));
    std::fs::create_dir(&path)?;
    let directory = TestDirectory(path);
    let options = SqliteConnectOptions::new().filename(directory.0.join("labels.sqlite"));
    let first_pool = connect(options.clone().create_if_missing(true)).await?;
    SQLITE_MIGRATOR.run(&first_pool).await?;
    let second_pool = connect(options).await?;
    let first = Services::new(&first_pool);
    let second = Services::new(&second_pool);
    let row = first.hierarchy(OWNER).await?;
    let label = first.new_label(LabelScope::Shared, "Shared").await?;

    let (left, right) = tokio::join!(
        first.assign(row.task, &label),
        second.assign(row.task, &label)
    );
    let (winner, rejected) = match (left, right) {
        (Ok(winner), Err(error)) | (Err(error), Ok(winner)) => (winner, error),
        results => panic!("one assignment should win: {results:?}"),
    };
    assert_eq!(rejected.code(), "DUPLICATE_ASSIGNMENT");
    let list = first
        .labels
        .assignments(OWNER, row.task, PaginationOptions::default())
        .await?;
    assert_eq!(list.total, 1);
    assert_eq!(list.items[0].id(), winner.id());

    let (left, right) = tokio::join!(
        first
            .labels
            .update(edit(label.record(), 5), rename("First edit")),
        second
            .labels
            .update(edit(label.record(), 5), rename("Second edit")),
    );
    let (winner, rejected) = match (left, right) {
        (Ok(winner), Err(error)) | (Err(error), Ok(winner)) => (winner, error),
        results => panic!("one metadata update should win: {results:?}"),
    };
    assert_eq!(rejected.code(), "STALE_REVISION");
    let stored = first.labels.get(OWNER, label.id()).await?;
    assert_eq!(stored.name(), winner.name());
    assert_eq!(stored.record().revision(), 2);
    first_pool.close().await;
    second_pool.close().await;
    Ok(())
}
