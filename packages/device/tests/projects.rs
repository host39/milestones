use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    ActivityAction, DomainResult, Edit, Goal, GoalService, PaginationOptions, Presentation,
    ProjectCounts, ProjectFields, ProjectFilter, ProjectHeader, ProjectPatch, ProjectRepository,
    ProjectScope, ProjectService, ProjectStatus, Record, Schedule, TaskStatus, ViewLayout,
    WorkFields, WorkHeader, WorkParent,
};
use milestones_device::Store;
use milestones_device::rows::{ProjectRow, WorkRow};
use uuid::Uuid;

fn at(microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(microseconds).expect("valid fixture timestamp")
}

fn edit(record: &Record, microseconds: i64) -> Edit {
    Edit {
        owner: record.owner(),
        actor: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(microseconds),
    }
}

fn fields(title: &str) -> ProjectFields {
    ProjectFields {
        title: title.into(),
        ..ProjectFields::default()
    }
}

fn service(device: &Store) -> ProjectService {
    ProjectService::new(
        Arc::new(device.clone()),
        Arc::new(GoalService::new(Arc::new(device.clone()))),
    )
}

async fn goal(device: &Store, owner: Uuid) -> DomainResult<Goal> {
    GoalService::new(Arc::new(device.clone()))
        .create(owner, None, at(0), "Health", Presentation::default(), 0)
        .await
}

#[tokio::test]
async fn metadata_pages_and_counts_preserve_scope_and_calendar_days() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let projects = service(&device);
    let goal = goal(&device, owner).await?;
    assert_eq!(
        projects.counts(owner, goal.id()).await?,
        ProjectCounts::default()
    );
    assert_eq!(
        projects
            .counts(other_owner, goal.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let id = Uuid::now_v7();
    let metadata = ProjectFields {
        title: "Garden".into(),
        presentation: Presentation {
            description: "Grow".into(),
            icon: "🍀".into(),
            color: Some([255, 0, 91]),
        },
        schedule: Schedule::new(Some(date(1, 1, 1)), Some(date(9999, 12, 31)))?,
        readme: "## Sow\n- Carrots".into(),
        archived: false,
    };
    let project = projects
        .create(owner, Some(id), at(-1), Some(goal.id()), metadata.clone())
        .await?;
    assert_eq!(projects.get(owner, id).await?, project);
    assert_eq!(
        projects.get(other_owner, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let first = edit(project.record(), 1);
    assert_eq!(
        projects
            .update(
                first,
                ProjectPatch {
                    goal_id: Some(Some(goal.id())),
                    title: Some(" Garden ".into()),
                    ..Default::default()
                }
            )
            .await?,
        project
    );
    let active = projects
        .update(
            first,
            ProjectPatch {
                status: Some(ProjectStatus::InProgress),
                ..Default::default()
            },
        )
        .await?;
    let history = projects
        .activity(owner, id, PaginationOptions::default())
        .await?;
    assert_eq!(history.total, 2);
    assert_eq!(history.items[0].action, ActivityAction::Created);
    assert_eq!(history.items[1].user_id, owner);
    assert_eq!(history.items[1].changed_fields, ["status"]);
    let unassigned = projects
        .create(owner, None, at(0), None, fields("No goal"))
        .await?;
    projects
        .create(other_owner, None, at(0), None, fields("Other"))
        .await?;
    let page = PaginationOptions::default();
    let dated = ProjectFilter::parse_at("goal:Health is:open has:start due:>@today+7d", at(0))?;
    assert_eq!(
        projects
            .list(owner, ProjectScope::Goal(goal.id()), false, &dated, page)
            .await?
            .items,
        std::slice::from_ref(&active)
    );
    assert_eq!(
        projects
            .list(
                owner,
                ProjectScope::Unassigned,
                false,
                &Default::default(),
                page
            )
            .await?
            .items,
        [unassigned]
    );
    assert_eq!(
        projects
            .list(owner, ProjectScope::All, false, &Default::default(), page)
            .await?
            .total,
        2
    );
    assert_eq!(
        projects.counts(owner, goal.id()).await?,
        ProjectCounts {
            in_progress: 1,
            ..Default::default()
        }
    );
    let archived = projects
        .update(
            edit(active.record(), 2),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        projects
            .list(owner, ProjectScope::All, true, &dated, page)
            .await?
            .items,
        [archived]
    );
    assert_eq!(
        projects.counts(owner, goal.id()).await?,
        ProjectCounts::default()
    );
    Ok(())
}

#[tokio::test]
async fn project_writes_require_open_creation_and_matching_parent_and_revision() -> DomainResult<()>
{
    let device = Store::default();
    let owner = Uuid::now_v7();
    let repo = device.clone();
    let record = Record::new(owner, None, at(0))?;
    for status in [ProjectStatus::InProgress, ProjectStatus::Completed] {
        let invalid = ProjectHeader::restore(record, None, fields("Bad"), status)?;
        assert!(
            repo.create(owner, &invalid, ViewLayout::Table)
                .await
                .is_err()
        );
    }
    let old = goal(&device, owner).await?;
    let new = goal(&device, owner).await?;
    let project = ProjectHeader::new(record, Some(&old), fields("Start"))?;
    repo.create(owner, &project, ViewLayout::Table).await?;
    let edit = edit(&record, 1);
    let mut left = project.clone();
    let mut right = project.clone();
    left.update(
        edit,
        Some(Some(&new)),
        fields("Left"),
        ProjectStatus::InProgress,
    )?;
    right.update(edit, Some(None), fields("Right"), ProjectStatus::Open)?;
    assert_eq!(
        repo.save(edit, None, &left, false)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(repo.get(owner, record.id()).await?, Some(project));
    let results = tokio::join!(
        repo.save(edit, Some(old.id()), &left, false),
        repo.save(edit, Some(old.id()), &right, false)
    );
    let (winner, conflict) = match results {
        (Ok(()), Err(err)) => (left, err),
        (Err(err), Ok(())) => (right, err),
        other => panic!("expected one winner, got {other:?}"),
    };
    assert_eq!(conflict.code(), "STALE_REVISION");
    assert_eq!(repo.get(owner, record.id()).await?, Some(winner));
    Ok(())
}

#[tokio::test]
async fn deleting_a_goal_serializes_with_linking_a_project() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let goals = GoalService::new(Arc::new(device.clone()));
    let projects = service(&device);
    let goal = goal(&device, owner).await?;
    let project = projects
        .create(owner, None, at(0), None, fields("Run"))
        .await?;
    let (deleted, linked) = tokio::join!(
        goals.delete(edit(goal.record(), 2)),
        projects.update(
            edit(project.record(), 1),
            ProjectPatch {
                goal_id: Some(Some(goal.id())),
                title: Some("Race".into()),
                ..Default::default()
            }
        )
    );
    deleted?;
    let loaded = projects.get(owner, project.id()).await?;
    assert_eq!(loaded.goal_id(), None);
    match linked {
        Ok(_) => {
            assert_eq!(loaded.record().revision(), 3);
            assert_eq!(loaded.fields().title, "Race");
        }
        Err(err) => {
            assert_eq!(err.code(), "ENTITY_NOT_FOUND");
            assert_eq!(loaded, project);
        }
    }
    // An in-flight write can still hold a live Goal loaded before the deletion.
    let stale = ProjectHeader::new(
        Record::new(owner, None, at(3))?,
        Some(&goal),
        fields("Stale"),
    )?;
    let rejected = device.create(owner, &stale, ViewLayout::Table).await;
    assert_eq!(rejected.unwrap_err().code(), "ENTITY_NOT_FOUND");
    Ok(())
}

fn child(
    device: &Store,
    project: &ProjectHeader,
    parent: Option<Uuid>,
    id: Uuid,
    updated: i64,
    revision: i64,
    deleted: bool,
) -> DomainResult<()> {
    let record = Record::restore(
        project.record().owner(),
        id,
        at(0),
        at(updated),
        revision,
        deleted.then(|| at(updated)),
    )?;
    let fields = WorkFields {
        title: "Work".into(),
        ..Default::default()
    };
    let parent = parent.map_or(WorkParent::Project(project.id()), |task_id| {
        WorkParent::Task {
            project_id: project.id(),
            task_id,
        }
    });
    let row = WorkRow {
        parent,
        item: WorkHeader::restore(record, fields, TaskStatus::Todo)?,
        links: Default::default(),
        values: Default::default(),
        ranks: Default::default(),
    };
    let bytes = serde_json::to_vec(&row).expect("fixture work");
    device.load([("work", id, Some(bytes.as_slice()))])
}

fn state(device: &Store, id: Uuid, kind: &str) -> DomainResult<(i64, i64, Option<i64>)> {
    let content = device.content(kind, id)?.expect("seeded record");
    let record = match kind {
        "work" => {
            let row: WorkRow = serde_json::from_slice(&content.bytes).expect("work record");
            *row.item.record()
        }
        "project" => {
            let row: ProjectRow = serde_json::from_slice(&content.bytes).expect("project record");
            *row.header.record()
        }
        _ => panic!("unexpected fixture kind {kind}"),
    };
    Ok((
        record.revision(),
        record.updated_at().as_microsecond(),
        record.deleted_at().map(Timestamp::as_microsecond),
    ))
}

#[tokio::test]
async fn cascade_rolls_back_exhausted_work_and_skips_existing_tombstones() -> DomainResult<()> {
    let device = Store::default();
    let owner = Uuid::now_v7();
    let projects = service(&device);
    let goal = goal(&device, owner).await?;
    let project = projects
        .create(owner, None, at(0), Some(goal.id()), fields("Race"))
        .await?;
    let [task, leaf, deleted] = std::array::from_fn(|_| Uuid::now_v7());
    child(&device, &project, None, task, 1, 1, false)?;
    child(&device, &project, Some(task), leaf, 3, i64::MAX, false)?;
    child(&device, &project, Some(task), deleted, 1, 1, true)?;
    let failed = projects.delete(edit(project.record(), 2)).await;
    assert_eq!(failed.unwrap_err().code(), "STALE_REVISION");
    assert_eq!(projects.get(owner, project.id()).await?, project);
    assert_eq!(state(&device, task, "work")?, (1, 1, None));
    assert_eq!(state(&device, leaf, "work")?, (i64::MAX, 3, None));
    assert_eq!(projects.counts(owner, goal.id()).await?.open, 1);
    assert_eq!(
        projects
            .activity(owner, project.id(), PaginationOptions::default())
            .await?
            .total,
        1
    );
    child(&device, &project, Some(task), leaf, 3, 1, false)?;
    projects.delete(edit(project.record(), 4)).await?;
    let history = projects
        .activity(
            owner,
            project.id(),
            PaginationOptions {
                limit: 1,
                offset: 1,
            },
        )
        .await?;
    assert_eq!(history.total, 2);
    assert_eq!(history.items[0].action, ActivityAction::Deleted);
    assert_eq!(history.items[0].occurred_at, at(4));
    assert_eq!(state(&device, project.id(), "project")?, (2, 4, Some(4)));
    for id in [task, leaf] {
        assert_eq!(state(&device, id, "work")?, (2, 4, Some(4)));
    }
    assert_eq!(state(&device, deleted, "work")?, (1, 1, Some(1)));
    assert_eq!(
        projects.counts(owner, goal.id()).await?,
        ProjectCounts::default()
    );
    assert_eq!(
        projects.get(owner, project.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}
