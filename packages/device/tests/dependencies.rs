use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    Dependency, DependencyId, DependencyScope, DependencyService, DomainResult, Edit, GoalService,
    PaginationOptions, ProjectFields, ProjectService, Record, WorkFields, WorkParent, WorkScope,
    WorkService,
};
use milestones_device::Store;
use uuid::Uuid;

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

async fn fixture(device: &Store, owner: Uuid) -> DomainResult<Fixture> {
    let projects = ProjectService::new(
        Arc::new(device.clone()),
        Arc::new(GoalService::new(Arc::new(device.clone()))),
    );
    let work = WorkService::new(Arc::new(device.clone()));
    let edges = DependencyService::new(Arc::new(device.clone()));
    let project = project(&projects, owner).await?;
    let project_id = project.project_id();
    let root = projects.get(owner, project_id).await?;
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

fn state(device: &Store, id: Uuid) -> DomainResult<(i64, Option<i64>, bool)> {
    let content = device
        .content("dependency", id)?
        .expect("seeded dependency");
    let row: Dependency = serde_json::from_slice(&content.bytes).expect("dependency");
    let record = row.record();
    Ok((
        record.revision(),
        record.deleted_at().map(Timestamp::as_microsecond),
        !record.is_deleted(),
    ))
}

fn revise(device: &Store, row: &Dependency, revision: i64) -> DomainResult<()> {
    let old = row.record();
    let record = Record::restore(
        old.owner(),
        old.id(),
        old.created_at(),
        old.updated_at(),
        revision,
        old.deleted_at(),
    )?;
    let revised = Dependency::restore(record, row.blocker(), row.blocked())?;
    let bytes = serde_json::to_vec(&revised).expect("fixture dependency");
    device.load([("dependency", old.id(), Some(bytes.as_slice()))])
}

#[tokio::test]
async fn scoped_edges_enforce_paths_ownership_and_typed_keys() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let f = fixture(&device, owner).await?;
    let edges = &f.edges;
    let dest = project(&f.projects, owner).await?;
    let foreign = project(&f.projects, other_owner).await?;
    let leaf = DependencyScope::Work(f.leaf);
    let id = Uuid::now_v7();
    let edge = edges.create(owner, leaf, dest, Some(id), at(3)).await?;
    assert_eq!(edge.id(), id);
    assert_eq!(edge.blocker(), DependencyId::Subtask(f.leaf.item_id));
    assert_eq!(edge.blocked(), DependencyId::Project(dest.project_id()));
    assert_eq!(edges.get(owner, id).await?, edge);
    let page = PaginationOptions::default();
    assert_eq!(
        edges.list(owner, page).await?.items,
        std::slice::from_ref(&edge)
    );
    assert_eq!(edges.list(other_owner, page).await?.total, 0);
    let change = edit(edge.record(), 4);
    let unauthorized = Edit {
        owner: other_owner,
        ..change
    };
    assert_eq!(
        edges.get(other_owner, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        edges.delete(unauthorized).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let second = project(&f.projects, other_owner).await?;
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
                .create(owner, f.project, invalid, None, at(4))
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

    assert_eq!(edges.get(owner, id).await?, edge);
    Ok(())
}

#[tokio::test]
async fn edits_check_the_whole_graph_and_only_live_pairs_are_reserved() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let f = fixture(&device, owner).await?;
    let edges = &f.edges;
    let a = DependencyScope::Work(f.leaf);
    let b = DependencyScope::Work(f.task);
    let c = project(&f.projects, owner).await?;
    edges.create(owner, a, b, None, at(3)).await?;
    edges.create(owner, b, c, None, at(3)).await?;
    let shortcut = edges.create(owner, a, c, None, at(3)).await?;
    let change = edit(shortcut.record(), 4);
    assert_eq!(edges.update(change, a, c).await?, shortcut);
    for (source, dest) in [(c, a), (a, a), (a, b)] {
        let id = Uuid::now_v7();
        assert_eq!(
            edges
                .create(owner, source, dest, Some(id), at(4))
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        assert!(!device.has("dependency", id));
        assert_eq!(
            edges.update(change, source, dest).await.unwrap_err().code(),
            "VALIDATION_ERROR"
        );
    }
    assert_eq!(edges.get(owner, shortcut.id()).await?, shortcut);
    let changed = edges.update(change, c, f.project).await?;
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(edges.get(owner, shortcut.id()).await?, changed);
    assert_eq!(
        edges.update(change, a, c).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(
        edges.delete(change).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    edges.delete(edit(changed.record(), 5)).await?;
    assert_eq!(state(&device, shortcut.id())?, (3, Some(5), false));
    assert!(edges.get(owner, shortcut.id()).await.is_err());
    assert_eq!(
        edges
            .create(owner, c, f.project, Some(shortcut.id()), at(6))
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    let replacement = edges.create(owner, c, f.project, None, at(6)).await?;
    assert_ne!(replacement.id(), shortcut.id());
    let page = edges
        .list(
            owner,
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!((page.total, page.items.len()), (3, 1));
    Ok(())
}

#[tokio::test]
async fn concurrent_inverse_and_disjoint_additions_cannot_close_cycles() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    for disjoint in [false, true] {
        let f = fixture(&device, owner).await?;
        let edges = &f.edges;
        let a = f.project;
        let b = project(&f.projects, owner).await?;
        // With two existing paths the competing edges share no project locks.
        let (source, dest) = if disjoint {
            let c = project(&f.projects, owner).await?;
            let d = project(&f.projects, owner).await?;
            edges.create(owner, b, c, None, at(3)).await?;
            edges.create(owner, d, a, None, at(3)).await?;
            (c, d)
        } else {
            (b, a)
        };
        let result = tokio::join!(
            edges.create(owner, a, b, None, at(4)),
            edges.create(owner, source, dest, None, at(4))
        );
        match result {
            (Ok(saved), Err(err)) | (Err(err), Ok(saved)) => {
                assert_eq!(err.code(), "VALIDATION_ERROR");
                assert_eq!(edges.get(owner, saved.id()).await?, saved);
            }
            other => panic!("expected one surviving addition, got {other:?}"),
        }
    }
    Ok(())
}

#[tokio::test]
async fn exhausted_edges_roll_back_hierarchy_removal_and_sibling_tombstones() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let f = fixture(&device, owner).await?;
    let edges = &f.edges;
    let task = DependencyScope::Work(f.task);
    let leaf = DependencyScope::Work(f.leaf);
    let dest = project(&f.projects, owner).await?;
    let kept = edges.create(owner, f.project, dest, None, at(3)).await?;
    let early = edges.create(owner, task, leaf, None, at(4)).await?;
    let late = edges.create(owner, leaf, dest, None, at(8)).await?;
    revise(&device, &late, i64::MAX)?;
    let root = f.projects.get(owner, f.project.project_id()).await?;
    let parent = f.work.get(owner, f.task.parent, f.task.item_id).await?;
    let step = f.work.get(owner, f.leaf.parent, f.leaf.item_id).await?;
    for result in [
        f.work.delete(f.leaf.parent, edit(step.record(), 5)).await,
        f.work.delete(f.task.parent, edit(parent.record(), 5)).await,
        f.projects.delete(edit(root.record(), 5)).await,
    ] {
        assert_eq!(result.unwrap_err().code(), "STALE_REVISION");
        for edge in [&kept, &early] {
            assert_eq!(state(&device, edge.id())?, (1, None, true));
        }
    }
    assert_eq!(f.projects.get(owner, root.id()).await?, root);
    assert_eq!(f.work.get(owner, f.task.parent, parent.id()).await?, parent);
    assert_eq!(f.work.get(owner, f.leaf.parent, step.id()).await?, step);
    assert_eq!(state(&device, early.id())?, (1, None, true));
    assert_eq!(state(&device, late.id())?, (i64::MAX, None, true));
    revise(&device, &late, 1)?;
    f.work
        .delete(f.task.parent, edit(parent.record(), 9))
        .await?;
    for edge in [early, late] {
        assert_eq!(state(&device, edge.id())?, (2, Some(9), false));
    }
    assert_eq!(edges.get(owner, kept.id()).await?, kept);
    assert_eq!(
        edges
            .create(owner, leaf, dest, None, at(10))
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

#[tokio::test]
async fn overlapping_project_cascades_only_bump_incident_edges_once() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let left = fixture(&device, owner).await?;
    let right = fixture(&device, owner).await?;
    let survivor = fixture(&device, owner).await?;
    let edges = &left.edges;
    let kept = edges
        .create(
            owner,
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
        removed.push(edges.create(owner, source, dest, None, at(3)).await?);
    }
    let a = left.projects.get(owner, left.project.project_id()).await?;
    let b = right
        .projects
        .get(owner, right.project.project_id())
        .await?;
    tokio::try_join!(
        left.projects.delete(edit(a.record(), 4)),
        right.projects.delete(edit(b.record(), 4)),
    )?;
    for edge in removed {
        assert_eq!(state(&device, edge.id())?, (2, Some(4), false));
    }
    assert_eq!(
        edges.list(owner, PaginationOptions::default()).await?.items,
        [kept]
    );
    Ok(())
}

#[tokio::test]
async fn concurrent_creations_and_redirects_cannot_outlive_endpoint_removal() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    for delete_project in [true, false] {
        let f = fixture(&device, owner).await?;
        let edges = &f.edges;
        let leaf = DependencyScope::Work(f.leaf);
        let dest = project(&f.projects, owner).await?;
        let source = project(&f.projects, owner).await?;
        let previous = edges.create(owner, source, dest, None, at(3)).await?;
        let root = f.projects.get(owner, f.project.project_id()).await?;
        let step = f.work.get(owner, f.leaf.parent, f.leaf.item_id).await?;
        let remove = async {
            if delete_project {
                f.projects.delete(edit(root.record(), 5)).await
            } else {
                f.work.delete(f.leaf.parent, edit(step.record(), 5)).await
            }
        };
        let (deleted, added, redirected) = tokio::join!(
            remove,
            edges.create(owner, leaf, dest, None, at(4)),
            edges.update(edit(previous.record(), 4), source, leaf),
        );
        deleted?;
        match added {
            Ok(edge) => assert_eq!(state(&device, edge.id())?, (2, Some(5), false)),
            Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
        }
        match redirected {
            Ok(edge) => assert_eq!(state(&device, edge.id())?, (3, Some(5), false)),
            Err(error) => {
                assert_eq!(error.code(), "ENTITY_NOT_FOUND");
                assert_eq!(edges.get(owner, previous.id()).await?, previous);
            }
        }
    }
    Ok(())
}
