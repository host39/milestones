use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, GoalService, LabelAssignment, LabelFields, LabelPatch, LabelScope,
    LabelService, PaginationOptions, ProjectFields, ProjectService, Record, Role, WorkFields,
    WorkParent, WorkScope, WorkService,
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

fn rename(name: &str) -> LabelPatch {
    LabelPatch {
        name: Some(name.into()),
        ..LabelPatch::default()
    }
}

fn fields(name: &str) -> LabelFields {
    LabelFields {
        name: name.into(),
        color: [255, 0, 92],
        description: "Training\nplan".into(),
    }
}

struct Fixture {
    labels: LabelService,
    projects: ProjectService,
    work: WorkService,
    project_id: Uuid,
    task: WorkScope,
    leaf: WorkScope,
}

async fn fixture(device: &Store, owner: Uuid) -> DomainResult<Fixture> {
    let projects = ProjectService::new(
        Arc::new(device.clone()),
        Arc::new(GoalService::new(Arc::new(device.clone()))),
    );
    let work = WorkService::new(Arc::new(device.clone()));
    let labels = LabelService::new(Arc::new(device.clone()));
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
    let project_id = project.id();
    let parent = WorkParent::Project(project_id);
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
        project_id,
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
        labels,
        projects,
        work,
        project_id,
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

fn link(device: &Store, id: Uuid) -> DomainResult<(i64, Option<i64>, bool)> {
    let content = device
        .content("label_assignment", id)?
        .expect("seeded assignment");
    let row: LabelAssignment = serde_json::from_slice(&content.bytes).expect("assignment");
    let record = row.record();
    Ok((
        record.revision(),
        record.deleted_at().map(Timestamp::as_microsecond),
        !record.is_deleted(),
    ))
}

fn assignment_revision(device: &Store, row: &LabelAssignment, revision: i64) -> DomainResult<()> {
    let old = row.record();
    let record = Record::restore(
        old.owner(),
        old.id(),
        old.created_at(),
        old.updated_at(),
        revision,
        old.deleted_at(),
    )?;
    let data = serde_json::to_vec(&row.clone().with_record(record)).expect("fixture assignment");
    device.load([("label_assignment", old.id(), Some(data.as_slice()))])
}

#[tokio::test]
async fn visibility_and_assignment_follow_owner_and_project_scope() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let f = fixture(&device, owner).await?;
    let other = fixture(&device, owner).await?;
    let labels = &f.labels;
    let page = PaginationOptions::default();
    let local = LabelScope::Project(f.project_id);
    let shared = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
        .await?;
    let id = Uuid::now_v7();
    let label = labels
        .create(owner, local, Some(id), at(3), fields(" Local "))
        .await?;
    assert_eq!(label.id(), id);
    assert_eq!(labels.get(owner, id).await?, label);
    assert_eq!(
        labels.get(other_owner, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    assert!(
        labels
            .available(other_owner, f.project_id, Role::Owner, page)
            .await
            .is_err()
    );
    assert_eq!(
        labels.list(owner, local, page).await?.items,
        std::slice::from_ref(&label)
    );
    assert_eq!(
        labels
            .available(owner, other.project_id, Role::Owner, page)
            .await?
            .items,
        [shared]
    );
    assert_eq!(
        labels
            .available(owner, f.project_id, Role::Editor, page)
            .await?
            .total,
        2
    );
    let change = edit(label.record(), 4);
    assert_eq!(labels.update(change, rename("Local")).await?, label);
    let renamed = labels.update(change, rename("New")).await?;
    assert_eq!(renamed.scope(), local);
    assert_eq!(labels.get(owner, id).await?, renamed);
    assert_eq!(
        labels.delete(change).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(
        labels
            .assign(owner, other.task, id, None, at(5))
            .await
            .unwrap_err()
            .code(),
        "LABEL_SCOPE"
    );
    assert!(
        labels
            .assign(other_owner, f.task, id, None, at(5))
            .await
            .is_err()
    );
    let wrong = WorkScope {
        parent: f.task.parent,
        item_id: f.leaf.item_id,
    };
    assert!(labels.assign(owner, wrong, id, None, at(5)).await.is_err());
    let assigned = labels.assign(owner, f.leaf, id, None, at(5)).await?;
    assert_eq!(
        labels
            .available(owner, f.project_id, Role::Viewer, page)
            .await?
            .items,
        [renamed]
    );
    assert_eq!(
        labels.assignments(owner, f.leaf, page).await?.items,
        [assigned]
    );
    assert_eq!(labels.assignments(owner, f.task, page).await?.total, 0);
    Ok(())
}

#[tokio::test]
async fn duplicate_links_and_reserved_ids_are_distinct_and_tombstones_release_the_pair()
-> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let Fixture {
        labels, work, task, ..
    } = fixture(&device, owner).await?;
    let before = work.get(owner, task.parent, task.item_id).await?;
    let label = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
        .await?;
    let left = Uuid::now_v7();
    let right = Uuid::now_v7();
    let results = tokio::join!(
        labels.assign(owner, task, label.id(), Some(left), at(4)),
        labels.assign(owner, task, label.id(), Some(right), at(4))
    );
    let (saved, rejected, unused) = match results {
        (Ok(saved), Err(err)) => (saved, err, right),
        (Err(err), Ok(saved)) => (saved, err, left),
        other => panic!("expected exactly one assignment, got {other:?}"),
    };
    assert_eq!(rejected.code(), "DUPLICATE_ASSIGNMENT");
    assert!(!device.has("label_assignment", unused));
    let remove = edit(saved.record(), 5);
    let stale = Edit {
        expected_revision: 2,
        ..remove
    };
    assert_eq!(
        labels.unassign(task, stale).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(link(&device, saved.id())?, (1, None, true));
    labels.unassign(task, remove).await?;
    assert_eq!(link(&device, saved.id())?, (2, Some(5), false));
    let duplicate = labels
        .assign(owner, task, label.id(), Some(saved.id()), at(6))
        .await;
    assert_eq!(duplicate.unwrap_err().code(), "DUPLICATE_ID");
    let assigned = labels
        .assign(owner, task, label.id(), Some(unused), at(6))
        .await?;
    assert_eq!(link(&device, assigned.id())?, (1, None, true));
    assert_eq!(work.get(owner, task.parent, task.item_id).await?, before);
    Ok(())
}

#[tokio::test]
async fn exhausted_links_force_rollback_of_each_affected_cascade() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let Fixture {
        labels,
        projects,
        work,
        project_id,
        task,
        leaf,
    } = fixture(&device, owner).await?;
    let label = labels
        .create(
            owner,
            LabelScope::Project(project_id),
            None,
            at(3),
            fields("Local"),
        )
        .await?;
    let a = labels.assign(owner, task, label.id(), None, at(4)).await?;
    let b = labels.assign(owner, leaf, label.id(), None, at(8)).await?;
    assignment_revision(&device, &b, i64::MAX)?;
    let project = projects.get(owner, project_id).await?;
    let parent = work.get(owner, task.parent, task.item_id).await?;
    let step = work.get(owner, leaf.parent, leaf.item_id).await?;
    for failed in [
        labels.delete(edit(label.record(), 5)).await,
        work.delete(leaf.parent, edit(step.record(), 5)).await,
        work.delete(task.parent, edit(parent.record(), 5)).await,
        projects.delete(edit(project.record(), 5)).await,
    ] {
        assert_eq!(failed.unwrap_err().code(), "REVISION_LIMIT");
        assert_eq!(link(&device, a.id())?, (1, None, true));
        assert_eq!(link(&device, b.id())?, (i64::MAX, None, true));
    }
    assert_eq!(projects.get(owner, project_id).await?, project);
    assert_eq!(labels.get(owner, label.id()).await?, label);
    assignment_revision(&device, &b, 1)?;
    work.delete(task.parent, edit(parent.record(), 9)).await?;
    for id in [a.id(), b.id()] {
        assert_eq!(link(&device, id)?, (2, Some(9), false));
    }
    assert_eq!(labels.get(owner, label.id()).await?, label);
    Ok(())
}

#[tokio::test]
async fn overlapping_project_and_shared_label_removals_do_not_double_bump() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let Fixture {
        labels,
        projects,
        project_id,
        task,
        leaf,
        ..
    } = fixture(&device, owner).await?;
    let other = fixture(&device, owner).await?;
    let shared = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
        .await?;
    let local = labels
        .create(
            owner,
            LabelScope::Project(project_id),
            None,
            at(3),
            fields("Local"),
        )
        .await?;
    let survivor = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Other"))
        .await?;
    let mut removed = Vec::new();
    for scope in [task, leaf, other.task] {
        removed.push(
            labels
                .assign(owner, scope, shared.id(), None, at(4))
                .await?,
        );
    }
    removed.push(labels.assign(owner, leaf, local.id(), None, at(4)).await?);
    let kept = labels
        .assign(owner, other.task, survivor.id(), None, at(4))
        .await?;
    let project = projects.get(owner, project_id).await?;
    tokio::try_join!(
        projects.delete(edit(project.record(), 5)),
        labels.delete(edit(shared.record(), 5)),
    )?;
    for assignment in removed {
        assert_eq!(link(&device, assignment.id())?, (2, Some(5), false));
    }
    assert!(labels.get(owner, local.id()).await.is_err());
    assert_eq!(link(&device, kept.id())?, (1, None, true));
    assert_eq!(labels.get(owner, survivor.id()).await?, survivor);
    Ok(())
}

#[tokio::test]
async fn assignment_cannot_outlive_concurrent_label_or_work_removal() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    for delete_label in [true, false] {
        let Fixture {
            labels, work, leaf, ..
        } = fixture(&device, owner).await?;
        let label = labels
            .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
            .await?;
        let item = work.get(owner, leaf.parent, leaf.item_id).await?;
        let remove = async {
            if delete_label {
                labels.delete(edit(label.record(), 5)).await
            } else {
                work.delete(leaf.parent, edit(item.record(), 5)).await
            }
        };
        let (deleted, assigned) =
            tokio::join!(remove, labels.assign(owner, leaf, label.id(), None, at(4)));
        deleted?;
        match assigned {
            Ok(saved) => assert_eq!(link(&device, saved.id())?, (2, Some(5), false)),
            Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
        }
    }
    Ok(())
}
