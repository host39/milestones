use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentRepository, AttachmentScope, AttachmentService,
    AttachmentTarget, DomainError, DomainResult, Edit, GoalService, PaginationOptions,
    ProjectFields, ProjectService, Record, WorkFields, WorkParent, WorkScope, WorkService,
};
use milestones_device::Store;
use milestones_device::rows::{AttachmentRow, WorkRow};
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

async fn fixture(device: &Store, owner: Uuid) -> DomainResult<Fixture> {
    let projects = ProjectService::new(
        Arc::new(device.clone()),
        Arc::new(GoalService::new(Arc::new(device.clone()))),
    );
    let work = WorkService::new(Arc::new(device.clone()));
    let files = AttachmentService::new(Arc::new(device.clone()));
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

fn state(device: &Store, id: Uuid) -> DomainResult<(i64, Option<i64>)> {
    let record = if let Some(content) = device.content("attachment", id)? {
        let row: AttachmentRow = serde_json::from_slice(&content.bytes).expect("attachment");
        *row.item.record()
    } else {
        let content = device.content("work", id)?.expect("seeded work");
        let row: WorkRow = serde_json::from_slice(&content.bytes).expect("work record");
        *row.item.record()
    };
    Ok((
        record.revision(),
        record.deleted_at().map(Timestamp::as_microsecond),
    ))
}

fn put_attachment(
    device: &Store,
    item: &Attachment,
    record: Record,
    key: Uuid,
) -> DomainResult<()> {
    let fields = AttachmentFields {
        file_name: item.file_name().to_owned(),
        media_type: item.media_type().to_owned(),
        byte_size: item.byte_size(),
    };
    let item = Attachment::restore_stored(record, item.target(), fields, key)?;
    let bytes = serde_json::to_vec(&AttachmentRow { item, key: None }).expect("fixture attachment");
    device.load([("attachment", record.id(), Some(bytes.as_slice()))])
}

#[tokio::test]
async fn goal_files_enforce_owner_type_and_atomic_deletion() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
    let goals = GoalService::new(Arc::new(device.clone()));
    let goal = goals
        .create(owner, None, at(1), "Garden", Default::default(), 0)
        .await?;
    let foreign = goals
        .create(other, None, at(1), "Race", Default::default(), 0)
        .await?;
    let task = fixture(&device, owner).await?.task;
    let files = AttachmentService::new(Arc::new(device.clone()));
    let scope = AttachmentScope::Goal(goal.id());
    let sized = || AttachmentFields {
        byte_size: 5,
        ..fields("plan")
    };
    let file = files.create(owner, scope, None, at(5), sized()).await?;
    assert_eq!(file.target(), AttachmentTarget::Goal(goal.id()));
    assert_eq!(files.get(owner, scope, file.id()).await?, file);
    for id in [foreign.id(), task.item_id] {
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
    assert_eq!(files.get(owner, scope, file.id()).await?, file);
    let (deleted, racing) = tokio::join!(
        goals.delete(edit(goal.record(), 7)),
        files.create(owner, scope, None, at(6), fields("concurrent"))
    );
    deleted?;
    match racing {
        Ok(item) => assert_eq!(state(&device, item.id())?, (2, Some(7))),
        Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
    }
    assert_eq!(state(&device, file.id())?, (2, Some(7)));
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

#[tokio::test]
async fn metadata_round_trips_with_live_typed_owner_scope() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let Fixture {
        files, task, leaf, ..
    } = fixture(&device, owner).await?;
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
    assert_eq!(state(&device, id)?, (3, Some(5)));
    assert_eq!(files.list(owner, leaf, page).await?.total, 0);
    assert_eq!(
        files
            .create(owner, task, Some(id), at(6), fields("reuse"))
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    assert_eq!(state(&device, leaf.item_id)?, (1, None));
    assert_eq!(state(&device, task.item_id)?, (2, None));
    Ok(())
}

#[tokio::test]
async fn task_cascade_rolls_back_on_an_exhausted_leaf_attachment() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let Fixture {
        files,
        work,
        task,
        leaf,
        ..
    } = fixture(&device, owner).await?;
    let parent = work.get(owner, task.parent, task.item_id).await?;
    let a = files
        .create(owner, task, None, at(3), fields("training"))
        .await?;
    let b = files
        .create(owner, leaf, None, at(6), fields("warmup"))
        .await?;
    let old = b.record();
    let exhausted = Record::restore(
        old.owner(),
        old.id(),
        old.created_at(),
        old.updated_at(),
        i64::MAX,
        None,
    )?;
    put_attachment(&device, &b, exhausted, b.file_id())?;
    let failed = work.delete(task.parent, edit(parent.record(), 5)).await;
    assert_eq!(failed.unwrap_err().code(), "STALE_REVISION");
    assert_eq!(work.get(owner, task.parent, task.item_id).await?, parent);
    assert_eq!(files.get(owner, task, a.id()).await?, a);
    assert_eq!(state(&device, b.id())?, (i64::MAX, None));
    put_attachment(&device, &b, *b.record(), b.file_id())?;
    work.delete(task.parent, edit(parent.record(), 7)).await?;
    for id in [a.id(), b.id(), leaf.item_id] {
        assert_eq!(state(&device, id)?, (2, Some(7)));
    }
    assert!(
        files
            .create(owner, task, None, at(8), fields("late"))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn deleting_a_leaf_then_project_preserves_tombstones_and_unrelated_files() -> DomainResult<()>
{
    let device = Store::default();
    let owner = Uuid::now_v7();
    let Fixture {
        projects,
        work,
        files,
        task,
        leaf,
    } = fixture(&device, owner).await?;
    let other = fixture(&device, owner).await?;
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
    assert_eq!(state(&device, b.id())?, (2, Some(4)));
    assert_eq!(files.get(owner, task, a.id()).await?, a);
    let project = projects.get(owner, task.parent.project_id()).await?;
    projects.delete(edit(project.record(), 5)).await?;
    assert_eq!(state(&device, a.id())?, (2, Some(5)));
    assert_eq!(state(&device, b.id())?, (2, Some(4)));
    assert_eq!(files.get(owner, other.task, c.id()).await?, c);
    Ok(())
}

#[tokio::test]
async fn concurrent_updates_and_project_deletion_never_leave_orphans() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let Fixture {
        projects,
        files,
        task,
        leaf,
        ..
    } = fixture(&device, owner).await?;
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
    assert_eq!(state(&device, file.id())?, (3, Some(6)));
    match created {
        Ok(item) => assert_eq!(state(&device, item.id())?, (2, Some(6))),
        Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
    }
    Ok(())
}

#[tokio::test]
async fn changing_only_the_file_key_invalidates_inflight_edits() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
    let Fixture { files, task, .. } = fixture(&device, owner).await?;
    let original = files
        .create(owner, task, None, at(3), fields("original"))
        .await?;
    let repo = device.clone();
    let id = original.id();
    let key = Uuid::now_v7();
    put_attachment(&device, &original, *original.record(), key)?;
    let change = edit(original.record(), 4);
    let mut rename = original.clone();
    rename.update(change, fields("wrong"))?;
    let mut delete = original;
    delete.delete(change)?;
    for old in [rename, delete] {
        let error = repo.save(task.into(), change, &old).await.unwrap_err();
        assert_eq!(error.code(), "STALE_REVISION");
        assert_eq!(state(&device, id)?, (1, None));
    }
    assert!(repo.get(other, task.into(), id).await?.is_none());
    let current = files.get(owner, task, id).await?;
    assert_eq!(current.file_name(), "original");
    assert_eq!(current.file_id(), key);
    assert_eq!(files.delete(task, change).await?, key);
    Ok(())
}

#[tokio::test]
async fn metadata_rejects_paths_controls_and_oversized_lengths() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let row = fixture(&device, owner).await?;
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
        assert!(!device.has("attachment", unused_id));
    }
    assert_eq!(row.files.get(owner, row.task, valid.id()).await?, valid);
    Ok(())
}
