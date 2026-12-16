use std::path::PathBuf;
use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    Dependency, DependencyId, DependencyScope, DependencyService, DomainResult, Edit, GoalService,
    PaginationOptions, ProjectFields, ProjectService, Record, WorkFields, WorkParent, WorkScope,
    WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    SqliteDependencyRepository, SqliteGoalRepository, SqliteProjectRepository, SqliteWorkRepository,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::types::Uuid;
use sqlx::{SqlitePool, query, query_as};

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
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.foreign_keys(true))
        .await
}

async fn database() -> Result<SqlitePool, Box<dyn std::error::Error>> {
    let pool = connect(SqliteConnectOptions::new().in_memory(true)).await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    Ok(pool)
}

fn at(microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(microseconds).expect("valid fixture timestamp")
}

fn edit(record: &Record, time: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(time),
    }
}

struct Services {
    projects: ProjectService,
    work: WorkService,
    dependencies: DependencyService,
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
            dependencies: DependencyService::new(Arc::new(SqliteDependencyRepository::new(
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
                at(1),
                None,
                ProjectFields {
                    title: "Launch".into(),
                    ..ProjectFields::default()
                },
            )
            .await?;
        let tasks = WorkParent::Project(project.id());
        let task = self
            .work
            .create(
                tasks,
                edit(project.record(), 2),
                None,
                WorkFields {
                    title: "Review".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        let leaves = WorkParent::Task {
            project_id: project.id(),
            task_id: task.id(),
        };
        let leaf = self
            .work
            .create(
                leaves,
                edit(task.record(), 3),
                None,
                WorkFields {
                    title: "Read draft".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        Ok(Hierarchy {
            project: DependencyScope::Project(project.id()),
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

    async fn link(
        &self,
        blocker: DependencyScope,
        blocked: DependencyScope,
        time: i64,
    ) -> DomainResult<Dependency> {
        self.dependencies
            .create(OWNER, blocker, blocked, None, at(time))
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

struct Hierarchy {
    project: DependencyScope,
    task: WorkScope,
    leaf: WorkScope,
}

#[derive(Debug, Eq, PartialEq, sqlx::FromRow)]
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

async fn tombstone(pool: &SqlitePool, id: Uuid, time: i64) -> TestResult {
    assert_eq!(
        lifecycle(pool, id).await?,
        Lifecycle {
            revision: 2,
            updated_at: time,
            deleted_at: Some(time),
        }
    );
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT active FROM dependencies WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_dependencies_round_trip_directed_scopes_and_isolate_owners() -> TestResult {
    let pool = database().await?;
    let services = Services::new(&pool);
    let source = services.hierarchy(OWNER).await?;
    let target = services.hierarchy(OWNER).await?;
    let foreign = services.hierarchy(OTHER_OWNER).await?;
    let leaf = DependencyScope::Work(source.leaf);
    let task = DependencyScope::Work(source.task);
    let first_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0201);
    let second_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0202);
    let second = services
        .dependencies
        .create(OWNER, task, target.project, Some(second_id), at(4))
        .await?;
    let first = services
        .dependencies
        .create(OWNER, leaf, task, Some(first_id), at(4))
        .await?;
    assert_eq!(
        (first.blocker(), first.blocked()),
        (
            DependencyId::Subtask(source.leaf.item_id),
            DependencyId::Task(source.task.item_id),
        )
    );
    assert_eq!(
        (second.blocker(), second.blocked()),
        (
            DependencyId::Task(source.task.item_id),
            DependencyId::Project(target.project.project_id()),
        )
    );
    assert_eq!(services.dependencies.get(OWNER, first_id).await?, first);
    let foreign_edge = services
        .dependencies
        .create(
            OTHER_OWNER,
            foreign.project,
            DependencyScope::Work(foreign.leaf),
            None,
            at(4),
        )
        .await?;
    let page = services
        .dependencies
        .list(
            OWNER,
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!(page.total, 2);
    assert_eq!(page.items, [second]);
    let page = services
        .dependencies
        .list(OTHER_OWNER, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items, [foreign_edge]);
    assert_eq!(
        services
            .dependencies
            .get(OTHER_OWNER, first_id)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let foreign_edit = Edit {
        owner: OTHER_OWNER,
        ..edit(first.record(), 5)
    };
    assert_eq!(
        services
            .dependencies
            .update(
                foreign_edit,
                foreign.project,
                DependencyScope::Work(foreign.task)
            )
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        services
            .dependencies
            .delete(foreign_edit)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );

    let wrong_project = DependencyScope::Work(WorkScope {
        parent: target.task.parent,
        ..source.task
    });
    let wrong_task = DependencyScope::Work(WorkScope {
        parent: WorkParent::Task {
            project_id: source.project.project_id(),
            task_id: target.task.item_id,
        },
        ..source.leaf
    });
    let wrong_kind = DependencyScope::Work(WorkScope {
        parent: source.task.parent,
        ..source.leaf
    });
    for (blocker, blocked) in [
        (foreign.project, task),
        (leaf, DependencyScope::Work(foreign.task)),
        (wrong_project, target.project),
        (target.project, wrong_task),
        (wrong_kind, target.project),
    ] {
        assert_eq!(
            services.link(blocker, blocked, 5).await.unwrap_err().code(),
            "ENTITY_NOT_FOUND"
        );
    }
    assert_eq!(
        services
            .dependencies
            .update(edit(first.record(), 5), wrong_task, target.project)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(services.dependencies.get(OWNER, first_id).await?, first);
    Ok(())
}

#[tokio::test]
async fn sqlite_dependencies_enforce_graph_and_record_lifecycle() -> TestResult {
    let pool = database().await?;
    let services = Services::new(&pool);
    let source = services.hierarchy(OWNER).await?;
    let target = services.hierarchy(OWNER).await?;
    let [a, b, c] = [
        DependencyScope::Work(source.task),
        DependencyScope::Work(source.leaf),
        target.project,
    ];
    let original = services.link(a, b, 4).await?;
    services.link(b, c, 4).await?;
    for (blocker, blocked) in [(a, a), (a, b), (c, a)] {
        assert_eq!(
            services.link(blocker, blocked, 5).await.unwrap_err().code(),
            "VALIDATION_ERROR"
        );
    }
    let shortcut = services.link(a, c, 5).await?;
    assert_eq!(
        services
            .dependencies
            .update(edit(shortcut.record(), 6), c, a)
            .await
            .unwrap_err()
            .code(),
        "VALIDATION_ERROR"
    );
    assert_eq!(
        services.dependencies.get(OWNER, shortcut.id()).await?,
        shortcut
    );
    assert_eq!(
        services
            .dependencies
            .update(edit(original.record(), 7), a, b)
            .await?,
        original
    );

    let changed = services
        .dependencies
        .update(edit(original.record(), 8), b, a)
        .await?;
    assert_eq!(
        (changed.blocker(), changed.blocked()),
        (b.target(), a.target())
    );
    assert_eq!(changed.id(), original.id());
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(changed.record().updated_at(), at(8));
    assert_eq!(
        services
            .dependencies
            .update(edit(original.record(), 9), b, a)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(
        services
            .dependencies
            .delete(edit(original.record(), 9))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );

    services
        .dependencies
        .delete(edit(changed.record(), 9))
        .await?;
    assert_eq!(
        lifecycle(&pool, changed.id()).await?,
        Lifecycle {
            revision: 3,
            updated_at: 9,
            deleted_at: Some(9)
        }
    );
    assert_eq!(
        services
            .dependencies
            .get(OWNER, changed.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        services
            .dependencies
            .create(OWNER, b, a, Some(changed.id()), at(10))
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    let replacement = services.link(b, a, 10).await?;
    assert_ne!(replacement.id(), changed.id());
    let page = services
        .dependencies
        .list(OWNER, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 3);
    assert!(page.items.contains(&replacement));
    assert_eq!(lifecycle(&pool, source.task.item_id).await?.revision, 2);
    Ok(())
}

#[tokio::test]
async fn sqlite_dependencies_follow_endpoint_deletions() -> TestResult {
    let pool = database().await?;
    let services = Services::new(&pool);
    let leaf = services.hierarchy(OWNER).await?;
    let task = services.hierarchy(OWNER).await?;
    let project = services.hierarchy(OWNER).await?;
    let outside = services.hierarchy(OWNER).await?;
    let leaf_edge = services
        .link(DependencyScope::Work(leaf.leaf), outside.project, 4)
        .await?;
    let task_edge = services
        .link(outside.project, DependencyScope::Work(task.task), 4)
        .await?;
    let descendant_edge = services
        .link(DependencyScope::Work(task.leaf), outside.project, 4)
        .await?;
    let project_edge = services.link(project.project, outside.project, 4).await?;
    let project_descendant = services
        .link(outside.project, DependencyScope::Work(project.leaf), 4)
        .await?;
    let survivor = services
        .link(outside.project, DependencyScope::Work(outside.task), 4)
        .await?;

    services.delete_work(leaf.leaf, 5).await?;
    tombstone(&pool, leaf_edge.id(), 5).await?;
    assert_eq!(
        services
            .link(DependencyScope::Work(leaf.leaf), outside.project, 6)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    services.delete_work(task.task, 6).await?;
    tombstone(&pool, task_edge.id(), 6).await?;
    tombstone(&pool, descendant_edge.id(), 6).await?;
    services
        .delete_project(project.project.project_id(), 7)
        .await?;
    tombstone(&pool, project_edge.id(), 7).await?;
    tombstone(&pool, project_descendant.id(), 7).await?;
    services
        .delete_project(leaf.project.project_id(), 8)
        .await?;
    tombstone(&pool, leaf_edge.id(), 5).await?;
    let page = services
        .dependencies
        .list(OWNER, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items, [survivor]);
    Ok(())
}

#[tokio::test]
async fn sqlite_dependency_cascade_rolls_back_for_clock_and_revision() -> TestResult {
    let pool = database().await?;
    let services = Services::new(&pool);
    let source = services.hierarchy(OWNER).await?;
    let target = services.hierarchy(OWNER).await?;
    let safe = services.link(source.project, target.project, 4).await?;
    let late = services
        .link(target.project, DependencyScope::Work(source.leaf), 6)
        .await?;
    let source_id = source.project.project_id();
    let ids = [
        source_id,
        source.task.item_id,
        source.leaf.item_id,
        safe.id(),
        late.id(),
    ];
    let mut before = Vec::new();
    for id in ids {
        before.push(lifecycle(&pool, id).await?);
    }

    assert_eq!(
        services
            .delete_project(source_id, 5)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    for (id, previous) in ids.into_iter().zip(&before) {
        assert_eq!(&lifecycle(&pool, id).await?, previous);
    }
    query("UPDATE records SET revision = ? WHERE id = ?")
        .bind(i64::MAX)
        .bind(late.id())
        .execute(&pool)
        .await?;
    assert_eq!(
        services
            .delete_work(source.task, 7)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(
        services
            .delete_project(source_id, 7)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    for (id, previous) in ids[..4].iter().zip(&before) {
        assert_eq!(&lifecycle(&pool, *id).await?, previous);
    }
    let blocked = lifecycle(&pool, late.id()).await?;
    assert_eq!(
        blocked,
        Lifecycle {
            revision: i64::MAX,
            updated_at: 6,
            deleted_at: None
        }
    );
    let page = services
        .dependencies
        .list(OWNER, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 2);
    assert!(page.items.contains(&safe));
    Ok(())
}

#[tokio::test]
async fn sqlite_dependency_connections_serialize_cycles_and_endpoint_deletion() -> TestResult {
    let path = std::env::temp_dir().join(format!("milestones-dependencies-{}", Uuid::now_v7()));
    std::fs::create_dir(&path)?;
    let directory = TestDirectory(path);
    let options = SqliteConnectOptions::new().filename(directory.0.join("dependencies.sqlite"));
    let first_pool = connect(options.clone().create_if_missing(true)).await?;
    SQLITE_MIGRATOR.run(&first_pool).await?;
    let second_pool = connect(options).await?;
    let first = Services::new(&first_pool);
    let second = Services::new(&second_pool);
    let source = first.hierarchy(OWNER).await?;
    let target = first.hierarchy(OWNER).await?;

    let (left, right) = tokio::join!(
        first.link(source.project, target.project, 4),
        second.link(target.project, source.project, 4),
    );
    let (winner, rejected) = match (left, right) {
        (Ok(winner), Err(error)) | (Err(error), Ok(winner)) => (winner, error),
        results => panic!("one inverse edge should win: {results:?}"),
    };
    assert_eq!(rejected.code(), "VALIDATION_ERROR");
    let page = first
        .dependencies
        .list(OWNER, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items, [winner]);

    let (deleted, added) = tokio::join!(
        first.delete_project(source.project.project_id(), 6),
        second.link(DependencyScope::Work(source.leaf), target.project, 5),
    );
    deleted?;
    match added {
        Ok(edge) => tombstone(&first_pool, edge.id(), 6).await?,
        Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
    }
    let page = first
        .dependencies
        .list(OWNER, PaginationOptions::default())
        .await?;
    assert_eq!(page.total, 0);
    first_pool.close().await;
    second_pool.close().await;
    Ok(())
}
