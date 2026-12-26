use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    DomainResult, Edit, Estimate, GoalService, PaginationOptions, Priority, Progress,
    ProjectFields, ProjectHeader, ProjectService, ProjectStatus, Record, Schedule, TaskDetails,
    TaskStatus, WorkFields, WorkHeader, WorkParent, WorkPatch, WorkRepository, WorkScope,
    WorkService,
};
use milestones_device::Store;
use milestones_device::rows::WorkRow;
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

fn fields(title: &str) -> WorkFields {
    WorkFields {
        title: title.into(),
        ..Default::default()
    }
}

fn services(device: &Store) -> (ProjectService, WorkService) {
    (
        ProjectService::new(
            Arc::new(device.clone()),
            Arc::new(GoalService::new(Arc::new(device.clone()))),
        ),
        WorkService::new(Arc::new(device.clone())),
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

#[tokio::test]
async fn creation_checks_the_exact_parent_clock_revision_and_identity() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let (projects, work) = services(&device);
    let repo = device;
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

#[tokio::test]
async fn round_trips_planning_fields_and_scopes_manual_order() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let (projects, work) = services(&device);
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

#[tokio::test]
async fn competing_edits_serialize_project_completion_and_reopening() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let (projects, work) = services(&device);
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

fn row(device: &Store, id: Uuid) -> DomainResult<WorkRow> {
    let content = device.content("work", id)?.expect("seeded work");
    Ok(serde_json::from_slice(&content.bytes).expect("work record"))
}

fn state(device: &Store, id: Uuid) -> DomainResult<(i64, Option<i64>)> {
    let loaded = row(device, id)?;
    let record = loaded.item.record();
    Ok((
        record.revision(),
        record.deleted_at().map(Timestamp::as_microsecond),
    ))
}

#[tokio::test]
async fn leaves_bump_only_the_task_and_delete_atomically() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let (projects, work) = services(&device);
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
    let revise = |revision| -> DomainResult<()> {
        let mut row = row(&device, leaf.id())?;
        let old = row.item.record();
        let record = Record::restore(
            old.owner(),
            old.id(),
            old.created_at(),
            old.updated_at(),
            revision,
            old.deleted_at(),
        )?;
        row.item = WorkHeader::restore(record, row.item.fields().clone(), row.item.status())?;
        let bytes = serde_json::to_vec(&row).expect("fixture work");
        device.load([("work", leaf.id(), Some(bytes.as_slice()))])
    };
    revise(i64::MAX)?;
    assert_eq!(
        work.delete(tasks, edit(task.record(), 9))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(work.get(owner, tasks, task.id()).await?, task);
    assert_eq!(state(&device, leaf.id())?, (i64::MAX, None));
    assert_eq!(projects.get(owner, project.id()).await?, before);
    revise(renamed.record().revision())?;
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
    assert_eq!(state(&device, task.id())?, (4, Some(9)));
    assert_eq!(state(&device, leaf.id())?, (4, Some(9)));
    assert!(work.progress(owner, leaves).await.is_err());
    assert_eq!(work.progress(owner, tasks).await?, Progress::default());
    Ok(())
}

#[tokio::test]
async fn previously_observed_task_can_reopen_completed_project() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let (projects, work) = services(&device);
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

    let previous_edit = edit(first.record(), 5);
    work.update(
        parent,
        edit(second.record(), 4),
        WorkPatch {
            status: Some(TaskStatus::Done),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(
        projects.get(owner, project.id()).await?.status(),
        ProjectStatus::Completed
    );
    work.update(
        parent,
        previous_edit,
        WorkPatch {
            status: Some(TaskStatus::Todo),
            ..Default::default()
        },
    )
    .await?;
    let result = projects.get(owner, project.id()).await?;
    assert_eq!(result.status(), ProjectStatus::InProgress);
    assert_eq!(result.record().revision(), 6);
    assert_eq!(
        work.progress(owner, parent).await?,
        Progress { done: 1, total: 2 }
    );
    Ok(())
}
