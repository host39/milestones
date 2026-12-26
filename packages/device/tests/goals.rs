use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    ActivityAction, DomainError, DomainResult, Edit, Goal, GoalPatch, GoalRepository, GoalService,
    PaginationOptions, Presentation, ProjectFields, ProjectHeader, ProjectRepository,
    ProjectStatus, Record,
};
use milestones_device::Store;
use milestones_device::rows::ProjectRow;
use uuid::Uuid;

fn at(microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(microseconds).expect("valid fixture timestamp")
}

fn edit(goal: &Goal, microseconds: i64) -> Edit {
    Edit {
        id: goal.id(),
        owner: goal.record().owner(),
        actor: goal.record().owner(),
        expected_revision: goal.record().revision(),
        at: at(microseconds),
    }
}

#[tokio::test]
async fn round_trips_complete_goals_and_scopes_pages_by_owner() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let service = GoalService::new(Arc::new(device.clone()));
    let fields = Presentation {
        description: "Keep the whole text\nincluding line breaks.".into(),
        icon: "🌱".into(),
        color: Some([0, 255, 91]),
    };
    let id = Uuid::now_v7();
    let goal = service
        .create(owner, Some(id), at(-123), "Garden", fields, u32::MAX)
        .await?;
    assert_eq!(goal.id(), id);
    assert_eq!(service.get(owner, id).await?, goal);
    let unchanged = service
        .update(
            edit(&goal, 1),
            GoalPatch {
                title: Some("Garden".into()),
                ..GoalPatch::default()
            },
        )
        .await?;
    assert_eq!(unchanged, goal);
    let updated = service
        .update(
            edit(&goal, 2),
            GoalPatch {
                title: Some("Plant".into()),
                order: Some(9),
                ..GoalPatch::default()
            },
        )
        .await?;
    assert_eq!(updated.record().revision(), 2);
    assert_eq!(service.get(owner, id).await?, updated);

    service
        .create(
            other_owner,
            None,
            at(0),
            "Private",
            Presentation::default(),
            0,
        )
        .await?;
    assert_eq!(
        service.get(other_owner, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let wrong_owner = Edit {
        owner: other_owner,
        ..edit(&updated, 3)
    };
    assert_eq!(
        service.delete(wrong_owner).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );

    let sibling = service
        .create(owner, None, at(0), "Sibling", Presentation::default(), 9)
        .await?;
    let first = service
        .create(owner, None, at(0), "First", Presentation::default(), 0)
        .await?;
    let mut tied = [sibling, updated];
    tied.sort_by_key(Goal::id);
    let page = service
        .list(
            owner,
            &Default::default(),
            PaginationOptions {
                limit: 2,
                offset: 0,
            },
        )
        .await?;
    assert_eq!(page.total, 3);
    assert_eq!(page.items, [first, tied[0].clone()]);
    let page = service
        .list(
            owner,
            &Default::default(),
            PaginationOptions {
                limit: 2,
                offset: 2,
            },
        )
        .await?;
    assert_eq!(page.items, [tied[1].clone()]);
    Ok(())
}

#[tokio::test]
async fn concurrent_writers_cannot_overwrite_the_winner() -> DomainResult<()> {
    let device = Store::default();
    let (owner, _) = (Uuid::now_v7(), Uuid::now_v7());
    let repo = Arc::new(device.clone());
    let service = GoalService::new(repo.clone());
    let goal = service
        .create(owner, None, at(0), "Start", Presentation::default(), 0)
        .await?;
    let edit = edit(&goal, 1);
    let mut left = goal.clone();
    let mut right = goal.clone();
    left.update(edit, "Left", Presentation::default(), 1)?;
    right.update(edit, "Right", Presentation::default(), 2)?;
    let results = tokio::join!(
        GoalRepository::save(repo.as_ref(), edit, &left),
        GoalRepository::save(repo.as_ref(), edit, &right)
    );
    let (winner, conflict) = match results {
        (Ok(()), Err(error)) => (left, error),
        (Err(error), Ok(())) => (right, error),
        other => panic!("expected exactly one winner, got {other:?}"),
    };
    assert_eq!(conflict.code(), "STALE_REVISION");
    assert_eq!(service.get(owner, goal.id()).await?, winner);
    let history = service
        .activity(owner, goal.id(), PaginationOptions::default())
        .await?;
    assert_eq!(history.total, 2);
    assert_eq!(history.items[1].action, ActivityAction::Updated);
    assert_eq!(history.items[1].changed_fields, ["title", "order"]);
    assert_eq!(history.items[1].user_id, owner);
    assert_eq!(
        service.delete(edit).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    Ok(())
}

fn project(
    device: &Store,
    goal: &Goal,
    id: Uuid,
    updated: i64,
    revision: i64,
    archived: bool,
    deleted: bool,
) -> DomainResult<()> {
    let record = Record::restore(
        goal.record().owner(),
        id,
        at(0),
        at(updated),
        revision,
        deleted.then(|| at(updated)),
    )?;
    let fields = ProjectFields {
        title: "Project".into(),
        archived,
        ..Default::default()
    };
    let row = ProjectRow {
        header: ProjectHeader::restore(record, Some(goal.id()), fields, ProjectStatus::Open)?,
        assistant_excluded: false,
        samples: Default::default(),
    };
    let bytes = serde_json::to_vec(&row)
        .map_err(|error| DomainError::internal("test.project.encode", error))?;
    device.load([("project", id, Some(bytes.as_slice()))])
}

fn link(device: &Store, id: Uuid) -> DomainResult<(Option<Uuid>, i64, i64)> {
    let content = device.content("project", id)?.expect("seeded project");
    let row: ProjectRow = serde_json::from_slice(&content.bytes)
        .map_err(|error| DomainError::internal("test.project.decode", error))?;
    Ok((
        row.header.goal_id(),
        row.header.record().revision(),
        row.header.record().updated_at().as_microsecond(),
    ))
}

#[tokio::test]
async fn deletion_and_detachment_commit_or_roll_back_together() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other_owner) = (Uuid::now_v7(), Uuid::now_v7());
    let service = GoalService::new(Arc::new(device.clone()));
    let goal = service
        .create(owner, None, at(0), "Goal", Presentation::default(), 0)
        .await?;
    let other = service
        .create(owner, None, at(0), "Other", Presentation::default(), 0)
        .await?;
    let [active, archived, deleted, unrelated] = std::array::from_fn(|_| Uuid::now_v7());
    project(&device, &goal, active, 1, 1, false, false)?;
    project(&device, &goal, archived, 3, i64::MAX, true, false)?;
    project(&device, &goal, deleted, 1, 1, false, true)?;
    project(&device, &other, unrelated, 1, 1, false, false)?;

    // An exhausted descendant revision must restore any links already detached.
    assert_eq!(
        service.delete(edit(&goal, 2)).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(service.get(owner, goal.id()).await?, goal);
    assert_eq!(link(&device, active)?, (Some(goal.id()), 1, 1));
    assert_eq!(link(&device, archived)?, (Some(goal.id()), i64::MAX, 3));

    assert_eq!(
        service
            .activity(owner, goal.id(), PaginationOptions::default())
            .await?
            .total,
        1
    );
    project(&device, &goal, archived, 3, 1, true, false)?;
    service.delete(edit(&goal, 4)).await?;
    for id in [active, archived] {
        let history =
            ProjectRepository::activity(&device, owner, id, PaginationOptions::default()).await?;
        assert_eq!(history.total, 1);
        assert_eq!(history.items[0].changed_fields, ["goalId"]);
        assert_eq!(history.items[0].revision, 2);
        assert_eq!(history.items[0].user_id, owner);
        assert_eq!(history.items[0].occurred_at, at(4));
    }
    for id in [deleted, unrelated] {
        assert_eq!(
            ProjectRepository::activity(&device, owner, id, PaginationOptions::default())
                .await?
                .total,
            0
        );
    }
    let history = service
        .activity(owner, goal.id(), PaginationOptions::default())
        .await?;
    assert_eq!(history.total, 2);
    assert_eq!(history.items[0].action, ActivityAction::Created);
    assert_eq!(history.items[1].action, ActivityAction::Deleted);
    assert_eq!(history.items[1].occurred_at, at(4));
    assert_eq!(
        service.get(owner, goal.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let content = device.content("goal", goal.id())?.expect("tombstone");
    let tombstone: Goal = serde_json::from_slice(&content.bytes)
        .map_err(|error| DomainError::internal("test.goal.decode", error))?;
    assert_eq!(tombstone.record().revision(), 2);
    assert_eq!(tombstone.record().updated_at(), at(4));
    assert_eq!(tombstone.record().deleted_at(), Some(at(4)));
    assert_eq!(link(&device, active)?, (None, 2, 4));
    assert_eq!(link(&device, archived)?, (None, 2, 4));
    assert_eq!(link(&device, deleted)?, (Some(goal.id()), 1, 1));
    assert_eq!(link(&device, unrelated)?, (Some(other.id()), 1, 1));

    for taken in [goal.id(), active] {
        let collision = service
            .create(
                other_owner,
                Some(taken),
                at(5),
                "Collision",
                Presentation::default(),
                0,
            )
            .await;
        assert_eq!(collision.unwrap_err().code(), "DUPLICATE_ID");
    }
    Ok(())
}

#[tokio::test]
async fn record_activity_survives_deletion_and_rejects_rewrites() -> DomainResult<()> {
    let device = Store::default();
    let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
    let service = GoalService::new(Arc::new(device.clone()));
    let goal = service
        .create(owner, None, at(1), "Plant", Presentation::default(), 0)
        .await?;
    let id = goal.id();
    let page = PaginationOptions::default();
    service
        .update(
            edit(&goal, 2),
            GoalPatch {
                title: Some(" Plant ".into()),
                ..Default::default()
            },
        )
        .await?;
    let changed = service
        .update(
            edit(&goal, 2),
            GoalPatch {
                color: Some(Some([0, 0, 0])),
                order: Some(4),
                ..Default::default()
            },
        )
        .await?;
    service.delete(edit(&changed, 2)).await?;
    let history = service.activity(owner, id, page).await?;
    assert_eq!(history.total, 3);
    let items = history.items;
    assert_eq!(items[0].action, ActivityAction::Created);
    assert_eq!(items[0].occurred_at, at(1));
    assert_eq!(items[1].action, ActivityAction::Updated);
    assert_eq!(items[1].changed_fields, ["color", "order"]);
    assert_eq!(items[2].action, ActivityAction::Deleted);
    assert_eq!(items[2].changed_fields, ["deletedAt"]);
    assert!(items.iter().all(|entry| entry.user_id == owner));
    assert_eq!(
        service.activity(other, id, page).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    for offset in 0..4 {
        let result = service
            .activity(owner, id, PaginationOptions { limit: 1, offset })
            .await?;
        assert_eq!(result.total, 3);
        assert_eq!(result.items.first(), items.get(offset as usize));
    }
    assert_eq!(
        service
            .update(
                edit(&goal, 3),
                GoalPatch {
                    title: Some("Attempted rewrite".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(service.activity(owner, id, page).await?.items, items);
    Ok(())
}
