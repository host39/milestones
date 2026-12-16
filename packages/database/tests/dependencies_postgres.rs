//! SQLx provisions an isolated database per test on the disposable PostgreSQL service.

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DependencyId, DependencyScope, DependencyService, DomainResult, Edit, PaginationOptions,
    ProjectFields, ProjectService, Record, WorkFields, WorkParent, WorkScope, WorkService,
};
use milestones_database::repositories::{
    PgDependencyRepository, PgProjectRepository, PgWorkRepository,
};
use sqlx::{PgPool, query, query_as, query_scalar};
use uuid::Uuid;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const OWNER: Uuid = Uuid::from_u128(1);
const OTHER: Uuid = Uuid::from_u128(2);

fn at(micros: i64) -> Timestamp {
    Timestamp::from_microsecond(micros).expect("valid fixture clock")
}

fn edit(record: &Record, micros: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(micros),
    }
}

struct Fixture {
    edges: DependencyService,
    projects: ProjectService,
    work: WorkService,
    project: DependencyScope,
    task: WorkScope,
    leaf: WorkScope,
}

async fn project(projects: &ProjectService, owner: Uuid) -> DomainResult<DependencyScope> {
    let fields = ProjectFields {
        title: "Launch".into(),
        ..Default::default()
    };
    let item = projects.create(owner, None, at(0), None, fields).await?;
    Ok(DependencyScope::Project(item.id()))
}

async fn fixture(pool: &PgPool) -> DomainResult<Fixture> {
    let projects = ProjectService::new(Arc::new(PgProjectRepository::new(pool.clone())));
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool.clone())));
    let edges = DependencyService::new(Arc::new(PgDependencyRepository::new(pool.clone())));
    let project = project(&projects, OWNER).await?;
    let project_id = project.project_id();
    let root = projects.get(OWNER, project_id).await?;
    let parent = WorkParent::Project(project_id);
    let fields = |title: &str| WorkFields {
        title: title.into(),
        ..Default::default()
    };
    let task = work
        .create(parent, edit(root.record(), 1), None, fields("Review"))
        .await?;
    let steps = WorkParent::Task {
        project_id,
        task_id: task.id(),
    };
    let leaf = work
        .create(steps, edit(task.record(), 2), None, fields("Read draft"))
        .await?;
    Ok(Fixture {
        projects,
        work,
        edges,
        project,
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

async fn state(pool: &PgPool, id: Uuid) -> sqlx::Result<(i64, Option<i64>, bool)> {
    query_as(
        "SELECT r.revision, r.deleted_at, d.active FROM dependencies d
              JOIN records r USING (owner_id, id, kind) WHERE r.id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scoped_edges_enforce_paths_ownership_and_typed_keys(pool: PgPool) -> TestResult {
    let f = fixture(&pool).await?;
    let edges = &f.edges;
    let dest = project(&f.projects, OWNER).await?;
    let foreign = project(&f.projects, OTHER).await?;
    let leaf = DependencyScope::Work(f.leaf);
    let id = Uuid::now_v7();
    let edge = edges.create(OWNER, leaf, dest, Some(id), at(3)).await?;
    assert_eq!(edge.id(), id);
    assert_eq!(edge.blocker(), DependencyId::Subtask(f.leaf.item_id));
    assert_eq!(edge.blocked(), DependencyId::Project(dest.project_id()));
    assert_eq!(edges.get(OWNER, id).await?, edge);
    let page = PaginationOptions::default();
    assert_eq!(
        edges.list(OWNER, page).await?.items,
        std::slice::from_ref(&edge)
    );
    assert_eq!(edges.list(OTHER, page).await?.total, 0);
    let change = edit(edge.record(), 4);
    let unauthorized = Edit {
        owner: OTHER,
        ..change
    };
    assert_eq!(
        edges.get(OTHER, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        edges.delete(unauthorized).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let second = project(&f.projects, OTHER).await?;
    assert_eq!(
        edges
            .update(unauthorized, foreign, second)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );

    let wrong_task = WorkParent::Task {
        project_id: f.project.project_id(),
        task_id: Uuid::now_v7(),
    };
    for invalid in [
        foreign,
        DependencyScope::Project(f.task.item_id),
        DependencyScope::Work(WorkScope {
            parent: f.task.parent,
            ..f.leaf
        }),
        DependencyScope::Work(WorkScope {
            parent: WorkParent::Project(dest.project_id()),
            ..f.task
        }),
        DependencyScope::Work(WorkScope {
            parent: wrong_task,
            ..f.leaf
        }),
    ] {
        assert_eq!(
            edges
                .create(OWNER, f.project, invalid, None, at(4))
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
        assert_eq!(
            edges
                .update(change, invalid, dest)
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
    }

    for (item, kind) in [(foreign.project_id(), "project"), (f.leaf.item_id, "task")] {
        let result =
            query("UPDATE dependencies SET blocker_id = $1, blocker_kind = $2 WHERE id = $3")
                .bind(item)
                .bind(kind)
                .bind(id)
                .execute(&pool)
                .await;
        assert!(
            result
                .unwrap_err()
                .as_database_error()
                .is_some_and(|err| err.is_foreign_key_violation())
        );
    }
    assert_eq!(edges.get(OWNER, id).await?, edge);
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn edits_check_the_whole_graph_and_only_live_pairs_are_reserved(pool: PgPool) -> TestResult {
    let f = fixture(&pool).await?;
    let edges = &f.edges;
    let a = DependencyScope::Work(f.leaf);
    let b = DependencyScope::Work(f.task);
    let c = project(&f.projects, OWNER).await?;
    edges.create(OWNER, a, b, None, at(3)).await?;
    edges.create(OWNER, b, c, None, at(3)).await?;
    let shortcut = edges.create(OWNER, a, c, None, at(3)).await?;
    let change = edit(shortcut.record(), 4);
    assert_eq!(edges.update(change, a, c).await?, shortcut);
    for (source, dest) in [(c, a), (a, a), (a, b)] {
        let id = Uuid::now_v7();
        assert_eq!(
            edges
                .create(OWNER, source, dest, Some(id), at(4))
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        let reserved: bool = query_scalar("SELECT EXISTS(SELECT 1 FROM records WHERE id=$1)")
            .bind(id)
            .fetch_one(&pool)
            .await?;
        assert!(!reserved);
        assert_eq!(
            edges.update(change, source, dest).await.unwrap_err().code(),
            "VALIDATION_ERROR"
        );
    }
    assert_eq!(edges.get(OWNER, shortcut.id()).await?, shortcut);
    let changed = edges.update(change, c, f.project).await?;
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(edges.get(OWNER, shortcut.id()).await?, changed);
    assert_eq!(
        edges.update(change, a, c).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(
        edges.delete(change).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    edges.delete(edit(changed.record(), 5)).await?;
    assert_eq!(state(&pool, shortcut.id()).await?, (3, Some(5), false));
    assert!(edges.get(OWNER, shortcut.id()).await.is_err());
    assert_eq!(
        edges
            .create(OWNER, c, f.project, Some(shortcut.id()), at(6))
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    let replacement = edges.create(OWNER, c, f.project, None, at(6)).await?;
    assert_ne!(replacement.id(), shortcut.id());
    let page = edges
        .list(
            OWNER,
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!((page.total, page.items.len()), (3, 1));
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn concurrent_inverse_and_disjoint_additions_cannot_close_cycles(pool: PgPool) -> TestResult {
    for disjoint in [false, true] {
        let f = fixture(&pool).await?;
        let edges = &f.edges;
        let a = f.project;
        let b = project(&f.projects, OWNER).await?;
        // With two existing paths the competing edges share no project locks.
        let (source, dest) = if disjoint {
            let c = project(&f.projects, OWNER).await?;
            let d = project(&f.projects, OWNER).await?;
            edges.create(OWNER, b, c, None, at(3)).await?;
            edges.create(OWNER, d, a, None, at(3)).await?;
            (c, d)
        } else {
            (b, a)
        };
        let result = tokio::join!(
            edges.create(OWNER, a, b, None, at(4)),
            edges.create(OWNER, source, dest, None, at(4))
        );
        match result {
            (Ok(saved), Err(err)) | (Err(err), Ok(saved)) => {
                assert_eq!(err.code(), "VALIDATION_ERROR");
                assert_eq!(edges.get(OWNER, saved.id()).await?, saved);
            }
            other => panic!("expected one surviving addition, got {other:?}"),
        }
    }
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn newer_edges_roll_back_hierarchy_removal_and_sibling_tombstones(
    pool: PgPool,
) -> TestResult {
    let f = fixture(&pool).await?;
    let edges = &f.edges;
    let task = DependencyScope::Work(f.task);
    let leaf = DependencyScope::Work(f.leaf);
    let dest = project(&f.projects, OWNER).await?;
    let kept = edges.create(OWNER, f.project, dest, None, at(3)).await?;
    let early = edges.create(OWNER, task, leaf, None, at(4)).await?;
    let late = edges.create(OWNER, leaf, dest, None, at(8)).await?;
    let root = f.projects.get(OWNER, f.project.project_id()).await?;
    let parent = f.work.get(OWNER, f.task.parent, f.task.item_id).await?;
    let step = f.work.get(OWNER, f.leaf.parent, f.leaf.item_id).await?;
    for result in [
        f.work.delete(f.leaf.parent, edit(step.record(), 5)).await,
        f.work.delete(f.task.parent, edit(parent.record(), 5)).await,
        f.projects.delete(edit(root.record(), 5)).await,
    ] {
        assert_eq!(result.unwrap_err().code(), "STALE_REVISION");
        for edge in [&kept, &early, &late] {
            assert_eq!(state(&pool, edge.id()).await?, (1, None, true));
        }
    }
    assert_eq!(f.projects.get(OWNER, root.id()).await?, root);
    assert_eq!(f.work.get(OWNER, f.task.parent, parent.id()).await?, parent);
    assert_eq!(f.work.get(OWNER, f.leaf.parent, step.id()).await?, step);
    f.work
        .delete(f.task.parent, edit(parent.record(), 9))
        .await?;
    for edge in [early, late] {
        assert_eq!(state(&pool, edge.id()).await?, (2, Some(9), false));
    }
    assert_eq!(edges.get(OWNER, kept.id()).await?, kept);
    assert_eq!(
        edges
            .create(OWNER, leaf, dest, None, at(10))
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn overlapping_project_cascades_only_bump_incident_edges_once(pool: PgPool) -> TestResult {
    let left = fixture(&pool).await?;
    let right = fixture(&pool).await?;
    let survivor = fixture(&pool).await?;
    let edges = &left.edges;
    let kept = edges
        .create(
            OWNER,
            survivor.project,
            DependencyScope::Work(survivor.task),
            None,
            at(3),
        )
        .await?;
    let mut removed = Vec::new();
    for (source, dest) in [
        (
            DependencyScope::Work(left.leaf),
            DependencyScope::Work(right.task),
        ),
        (left.project, right.project),
        (DependencyScope::Work(right.leaf), left.project),
        (survivor.project, DependencyScope::Work(right.task)),
    ] {
        removed.push(edges.create(OWNER, source, dest, None, at(3)).await?);
    }
    let a = left.projects.get(OWNER, left.project.project_id()).await?;
    let b = right
        .projects
        .get(OWNER, right.project.project_id())
        .await?;
    tokio::try_join!(
        left.projects.delete(edit(a.record(), 4)),
        right.projects.delete(edit(b.record(), 4)),
    )?;
    for edge in removed {
        assert_eq!(state(&pool, edge.id()).await?, (2, Some(4), false));
    }
    assert_eq!(
        edges.list(OWNER, PaginationOptions::default()).await?.items,
        [kept]
    );
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn concurrent_creations_and_redirects_cannot_outlive_endpoint_removal(
    pool: PgPool,
) -> TestResult {
    for delete_project in [true, false] {
        let f = fixture(&pool).await?;
        let edges = &f.edges;
        let leaf = DependencyScope::Work(f.leaf);
        let dest = project(&f.projects, OWNER).await?;
        let source = project(&f.projects, OWNER).await?;
        let previous = edges.create(OWNER, source, dest, None, at(3)).await?;
        let root = f.projects.get(OWNER, f.project.project_id()).await?;
        let step = f.work.get(OWNER, f.leaf.parent, f.leaf.item_id).await?;
        let remove = async {
            if delete_project {
                f.projects.delete(edit(root.record(), 5)).await
            } else {
                f.work.delete(f.leaf.parent, edit(step.record(), 5)).await
            }
        };
        let (deleted, added, redirected) = tokio::join!(
            remove,
            edges.create(OWNER, leaf, dest, None, at(4)),
            edges.update(edit(previous.record(), 4), source, leaf),
        );
        deleted?;
        match added {
            Ok(edge) => assert_eq!(state(&pool, edge.id()).await?, (2, Some(5), false)),
            Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
        }
        match redirected {
            Ok(edge) => assert_eq!(state(&pool, edge.id()).await?, (3, Some(5), false)),
            Err(error) => {
                assert_eq!(error.code(), "ENTITY_NOT_FOUND");
                assert_eq!(edges.get(OWNER, previous.id()).await?, previous);
            }
        }
    }
    Ok(())
}
