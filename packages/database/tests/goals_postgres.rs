//! SQLx creates a disposable database for each test on the PostgreSQL test service.

mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    ActivityAction, Edit, Goal, GoalPatch, GoalRepository, GoalService, PaginationOptions,
    Presentation, ProjectRepository,
};
use milestones_database::repositories::{PgGoalRepository, PgProjectRepository};
use sqlx::{PgPool, query, query_as};
use uuid::Uuid;

use crate::common::{TestResult, owners};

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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn round_trips_complete_goals_and_scopes_pages_by_owner(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let service = GoalService::new(Arc::new(PgGoalRepository::new(pool)));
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn concurrent_writers_cannot_overwrite_the_winner(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let repo = Arc::new(PgGoalRepository::new(pool));
    let service = GoalService::new(repo.clone());
    let goal = service
        .create(owner, None, at(0), "Start", Presentation::default(), 0)
        .await?;
    let edit = edit(&goal, 1);
    let mut left = goal.clone();
    let mut right = goal.clone();
    left.update(edit, "Left", Presentation::default(), 1)?;
    right.update(edit, "Right", Presentation::default(), 2)?;
    let results = tokio::join!(repo.save(edit, &left), repo.save(edit, &right));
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

async fn project(
    pool: &PgPool,
    goal: &Goal,
    updated: i64,
    archived: bool,
    deleted: bool,
) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    query(
        "WITH new_record AS (
           INSERT INTO records (id, owner_id, kind, created_at, updated_at, deleted_at)
           VALUES ($1, $2, 'project', 0, $3, $4) RETURNING id, owner_id
         )
         INSERT INTO projects (id, owner_id, goal_id, title, archived)
         SELECT id, owner_id, $5, 'Project', $6 FROM new_record",
    )
    .bind(id)
    .bind(goal.record().owner())
    .bind(updated)
    .bind(deleted.then_some(updated))
    .bind(goal.id())
    .bind(archived)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn link(pool: &PgPool, id: Uuid) -> sqlx::Result<(Option<Uuid>, i64, i64)> {
    query_as(
        "SELECT p.goal_id, r.revision, r.updated_at
              FROM projects p JOIN records r USING (owner_id, id, kind) WHERE r.id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn deletion_and_detachment_commit_or_roll_back_together(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let service = GoalService::new(Arc::new(PgGoalRepository::new(pool.clone())));
    let goal = service
        .create(owner, None, at(0), "Goal", Presentation::default(), 0)
        .await?;
    let other = service
        .create(owner, None, at(0), "Other", Presentation::default(), 0)
        .await?;
    let active = project(&pool, &goal, 1, false, false).await?;
    let archived = project(&pool, &goal, 3, true, false).await?;
    let deleted = project(&pool, &goal, 1, false, true).await?;
    let unrelated = project(&pool, &other, 1, false, false).await?;

    // The archived project's clock is ahead. Even the eligible link must be restored.
    assert_eq!(
        service.delete(edit(&goal, 2)).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(service.get(owner, goal.id()).await?, goal);
    assert_eq!(link(&pool, active).await?, (Some(goal.id()), 1, 1));
    assert_eq!(link(&pool, archived).await?, (Some(goal.id()), 1, 3));

    assert_eq!(
        service
            .activity(owner, goal.id(), PaginationOptions::default())
            .await?
            .total,
        1
    );
    service.delete(edit(&goal, 4)).await?;
    let projects = PgProjectRepository::new(pool.clone());
    for id in [active, archived] {
        let history = projects
            .activity(owner, id, PaginationOptions::default())
            .await?;
        assert_eq!(history.total, 1);
        assert_eq!(history.items[0].changed_fields, ["goalId"]);
        assert_eq!(history.items[0].revision, 2);
        assert_eq!(history.items[0].user_id, owner);
        assert_eq!(history.items[0].occurred_at, at(4));
    }
    for id in [deleted, unrelated] {
        assert_eq!(
            projects
                .activity(owner, id, PaginationOptions::default())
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
    assert!(
        query("UPDATE record_activity SET occurred_at = 5")
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        query("DELETE FROM record_activity")
            .execute(&pool)
            .await
            .is_err()
    );
    assert_eq!(
        service.get(owner, goal.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let tombstone: (i64, i64, i64) =
        query_as("SELECT revision, updated_at, deleted_at FROM records WHERE id = $1")
            .bind(goal.id())
            .fetch_one(&pool)
            .await?;
    assert_eq!(tombstone, (2, 4, 4));
    assert_eq!(link(&pool, active).await?, (None, 2, 4));
    assert_eq!(link(&pool, archived).await?, (None, 2, 4));
    assert_eq!(link(&pool, deleted).await?, (Some(goal.id()), 1, 1));
    assert_eq!(link(&pool, unrelated).await?, (Some(other.id()), 1, 1));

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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn record_activity_survives_deletion_and_rejects_rewrites(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let service = GoalService::new(Arc::new(PgGoalRepository::new(pool.clone())));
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
    assert!(
        query("UPDATE record_activity SET occurred_at = 5")
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        query("DELETE FROM record_activity")
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        query("TRUNCATE record_activity")
            .execute(&pool)
            .await
            .is_err()
    );
    assert_eq!(service.activity(owner, id, page).await?.items, items);
    Ok(())
}
