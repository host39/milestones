use std::path::PathBuf;
use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    ActivityAction, Edit, Goal, GoalPatch, GoalRepository, GoalService, PaginationOptions,
    Presentation, ProjectRepository, Record,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{SqliteGoalRepository, SqliteProjectRepository};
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

async fn database() -> Result<SqlitePool, Box<dyn std::error::Error>> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    assert_eq!(
        query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await?,
        1
    );
    SQLITE_MIGRATOR.run(&pool).await?;
    Ok(pool)
}

fn at(microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(microseconds).expect("valid fixture timestamp")
}

fn edit(goal: &Goal, microseconds: i64) -> Edit {
    Edit {
        owner: goal.record().owner(),
        id: goal.id(),
        expected_revision: goal.record().revision(),
        at: at(microseconds),
    }
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct ProjectLink {
    goal_id: Option<Uuid>,
    archived: bool,
    revision: i64,
    updated_at: i64,
    deleted_at: Option<i64>,
}

async fn insert_project(
    pool: &SqlitePool,
    goal: &Goal,
    archived: bool,
    revision: i64,
    updated_at: i64,
    deleted_at: Option<i64>,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    let owner = goal.record().owner();
    query(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at, deleted_at, revision)
         VALUES (?, ?, 'project', ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(owner)
    .bind(goal.record().created_at().as_microsecond())
    .bind(updated_at)
    .bind(deleted_at)
    .bind(revision)
    .execute(pool)
    .await?;
    query(
        "INSERT INTO projects (id, owner_id, goal_id, title, archived)
         VALUES (?, ?, ?, 'Exercise', ?)",
    )
    .bind(id)
    .bind(owner)
    .bind(goal.id())
    .bind(archived)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn project_link(pool: &SqlitePool, id: Uuid) -> Result<ProjectLink, sqlx::Error> {
    query_as(
        "SELECT projects.goal_id, projects.archived,
                records.revision, records.updated_at, records.deleted_at
         FROM projects JOIN records USING (owner_id, id, kind)
         WHERE projects.id = ?",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

#[tokio::test]
async fn sqlite_goals_round_trip_presentation_with_stable_owner_pages() -> TestResult {
    let repository = SqliteGoalRepository::new(database().await?);
    let service = GoalService::new(Arc::new(repository.clone()));
    let rich = Presentation {
        description: "Move **daily**\nHydrate after exercise.".into(),
        icon: "heart".into(),
        color: Some([0, 128, 255]),
    };
    let earlier_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0001);
    let later_id = Uuid::from_u128(0x018d_0000_0000_7000_8000_0000_0000_0002);
    let goal = service
        .create(
            OWNER,
            Some(later_id),
            at(-7),
            "  Healthy habits  ",
            rich.clone(),
            u32::MAX,
        )
        .await?;
    assert_eq!(goal.id(), later_id);
    assert_eq!(goal.record().created_at(), at(-7));
    assert_eq!(goal.record().revision(), 1);

    service
        .create(
            OWNER,
            Some(earlier_id),
            at(-6),
            "Learning",
            Presentation::default(),
            u32::MAX,
        )
        .await?;
    let other = service
        .create(
            OTHER_OWNER,
            None,
            at(-5),
            "Private",
            Presentation::default(),
            0,
        )
        .await?;
    assert!(repository.get(OTHER_OWNER, goal.id()).await?.is_none());
    assert_eq!(
        service
            .get(OTHER_OWNER, goal.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert!(
        service
            .update(
                Edit {
                    owner: OTHER_OWNER,
                    ..edit(&goal, 0)
                },
                GoalPatch {
                    title: Some("Foreign edit".into()),
                    ..GoalPatch::default()
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        service
            .list(OTHER_OWNER, PaginationOptions::default())
            .await?
            .items[0]
            .id(),
        other.id()
    );

    let page = service
        .list(
            OWNER,
            PaginationOptions {
                offset: 1,
                limit: 1,
            },
        )
        .await?;
    assert_eq!(page.total, 2);
    assert_eq!(page.items.len(), 1);
    let stored = &page.items[0];
    assert_eq!(stored.id(), later_id);
    assert_eq!(stored.title(), "Healthy habits");
    assert_eq!(stored.presentation(), &rich);
    assert_eq!(stored.order(), u32::MAX);
    assert_eq!(stored.record(), goal.record());
    assert_eq!(
        service.get(OWNER, earlier_id).await?.presentation().color,
        None
    );

    let no_op = service
        .update(
            edit(&goal, 5),
            GoalPatch {
                title: Some(" Healthy habits ".into()),
                ..GoalPatch::default()
            },
        )
        .await?;
    assert_eq!(no_op.record(), goal.record());
    assert_eq!(service.get(OWNER, later_id).await?.record(), goal.record());
    let changed = service
        .update(
            edit(&goal, 7),
            GoalPatch {
                title: Some("Fitness".into()),
                description: Some(String::new()),
                icon: Some(String::new()),
                color: Some(None),
                order: Some(0),
            },
        )
        .await?;
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(changed.record().updated_at(), at(7));
    let new_page = service.list(OWNER, PaginationOptions::default()).await?;
    assert_eq!(new_page.items[0].id(), later_id);
    assert_eq!(new_page.items[0].title(), "Fitness");
    assert_eq!(new_page.items[0].presentation(), &Presentation::default());
    Ok(())
}

#[tokio::test]
async fn sqlite_goal_saves_compare_and_swap_without_lost_updates() -> TestResult {
    let path = std::env::temp_dir().join(format!("milestones-goal-cas-{}", Uuid::now_v7()));
    std::fs::create_dir(&path)?;
    let directory = TestDirectory(path);
    let options = SqliteConnectOptions::new()
        .filename(directory.0.join("goals.sqlite"))
        .foreign_keys(true);
    let first_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone().create_if_missing(true))
        .await?;
    SQLITE_MIGRATOR.run(&first_pool).await?;
    let second_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let repository = SqliteGoalRepository::new(first_pool.clone());
    let second_repository = SqliteGoalRepository::new(second_pool.clone());
    let service = GoalService::new(Arc::new(repository.clone()));
    let original = service
        .create(OWNER, None, at(0), "Health", Presentation::default(), 0)
        .await?;
    let mut first = service.get(OWNER, original.id()).await?;
    let mut second = service.get(OWNER, original.id()).await?;
    let first_edit = edit(&first, 1);
    let second_edit = edit(&second, 2);
    first.update(first_edit, "Running", Presentation::default(), 2)?;
    second.update(second_edit, "Swimming", Presentation::default(), 3)?;

    let (left, right) = tokio::join!(
        repository.save(first_edit, &first),
        second_repository.save(second_edit, &second)
    );
    let (winner, rejected) = match (left, right) {
        (Ok(()), Err(error)) => (first, error),
        (Err(error), Ok(())) => (second, error),
        results => panic!("exactly one write should win: {results:?}"),
    };
    assert_eq!(rejected.code(), "STALE_REVISION");
    let stored = service.get(OWNER, original.id()).await?;
    assert_eq!(stored.record(), winner.record());
    assert_eq!(stored.title(), winner.title());
    assert_eq!(stored.order(), winner.order());
    assert_eq!(stored.record().revision(), 2);
    assert_eq!(
        service
            .update(
                edit(&original, 5),
                GoalPatch {
                    order: Some(stored.order()),
                    ..GoalPatch::default()
                }
            )
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );

    // A matching ID and revision alone are insufficient even for a direct repository caller.
    let mut foreign = Goal::restore(
        Record::restore(
            OTHER_OWNER,
            stored.id(),
            stored.record().created_at(),
            stored.record().updated_at(),
            stored.record().revision(),
            None,
        )?,
        stored.title(),
        stored.presentation().clone(),
        stored.order(),
    )?;
    let foreign_edit = edit(&foreign, 6);
    foreign.update(foreign_edit, "Foreign update", Presentation::default(), 9)?;
    assert!(repository.save(foreign_edit, &foreign).await.is_err());
    let unchanged = service.get(OWNER, original.id()).await?;
    assert_eq!(unchanged.record(), stored.record());
    assert_eq!(unchanged.title(), stored.title());
    first_pool.close().await;
    second_pool.close().await;
    Ok(())
}

#[tokio::test]
async fn sqlite_goal_delete_tombstones_and_detaches_only_live_linked_projects() -> TestResult {
    let pool = database().await?;
    let service = GoalService::new(Arc::new(SqliteGoalRepository::new(pool.clone())));
    let goal = service
        .create(OWNER, None, at(0), "Health", Presentation::default(), 0)
        .await?;
    let other = service
        .create(OWNER, None, at(0), "Home", Presentation::default(), 0)
        .await?;
    let foreign = service
        .create(
            OTHER_OWNER,
            None,
            at(0),
            "Private",
            Presentation::default(),
            0,
        )
        .await?;
    let live = insert_project(&pool, &goal, false, 1, 0, None).await?;
    let archived = insert_project(&pool, &goal, true, 1, 1, None).await?;
    let deleted = insert_project(&pool, &goal, false, 2, 2, Some(2)).await?;
    let unrelated = insert_project(&pool, &other, false, 1, 1, None).await?;
    let another_owner = insert_project(&pool, &foreign, false, 1, 1, None).await?;
    let unchanged = [
        (deleted, project_link(&pool, deleted).await?),
        (unrelated, project_link(&pool, unrelated).await?),
        (another_owner, project_link(&pool, another_owner).await?),
    ];

    assert!(
        service
            .delete(Edit {
                owner: OTHER_OWNER,
                ..edit(&goal, 3)
            })
            .await
            .is_err()
    );
    assert_eq!(project_link(&pool, live).await?.goal_id, Some(goal.id()));
    service.delete(edit(&goal, 3)).await?;
    let projects = SqliteProjectRepository::new(pool.clone());
    for id in [live, archived] {
        let history = projects
            .activity(OWNER, id, PaginationOptions::default())
            .await?;
        assert_eq!(history.total, 1);
        assert_eq!(history.items[0].changed_fields, ["goalId"]);
        assert_eq!(history.items[0].revision, 2);
        assert_eq!(history.items[0].user_id, OWNER);
        assert_eq!(history.items[0].occurred_at, at(3));
    }
    for id in [deleted, unrelated] {
        assert_eq!(
            projects
                .activity(OWNER, id, PaginationOptions::default())
                .await?
                .total,
            0
        );
    }
    assert_eq!(
        service.get(OWNER, goal.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        service
            .list(OWNER, PaginationOptions::default())
            .await?
            .total,
        1
    );
    let tombstone: (i64, i64, i64) =
        query_as("SELECT updated_at, deleted_at, revision FROM records WHERE id = ?")
            .bind(goal.id())
            .fetch_one(&pool)
            .await?;
    assert_eq!(tombstone, (3, 3, 2));
    assert_eq!(
        service
            .create(
                OWNER,
                Some(goal.id()),
                at(4),
                "Duplicate",
                Presentation::default(),
                0
            )
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );

    for (project, archived) in [(live, false), (archived, true)] {
        assert_eq!(
            project_link(&pool, project).await?,
            ProjectLink {
                goal_id: None,
                archived,
                revision: 2,
                updated_at: 3,
                deleted_at: None
            }
        );
    }
    for (project, before) in unchanged {
        assert_eq!(project_link(&pool, project).await?, before);
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_goal_delete_rolls_back_if_any_linked_project_cannot_be_detached() -> TestResult {
    let pool = database().await?;
    let service = GoalService::new(Arc::new(SqliteGoalRepository::new(pool.clone())));
    for (revision, updated_at) in [(i64::MAX, 0), (1, 20)] {
        let goal = service
            .create(OWNER, None, at(0), "Health", Presentation::default(), 0)
            .await?;
        let safe = insert_project(&pool, &goal, false, 1, 1, None).await?;
        let unsafe_edit = insert_project(&pool, &goal, true, revision, updated_at, None).await?;
        let safe_before = project_link(&pool, safe).await?;
        let unsafe_before = project_link(&pool, unsafe_edit).await?;

        assert!(service.delete(edit(&goal, 10)).await.is_err());
        assert_eq!(
            service
                .activity(OWNER, goal.id(), PaginationOptions::default())
                .await?
                .total,
            1
        );
        assert_eq!(service.get(OWNER, goal.id()).await?.record(), goal.record());
        assert_eq!(project_link(&pool, safe).await?, safe_before);
        assert_eq!(project_link(&pool, unsafe_edit).await?, unsafe_before);
    }
    Ok(())
}

#[tokio::test]
async fn record_activity_survives_deletion_and_rejects_rewrites() -> TestResult {
    let pool = database().await?;
    let service = GoalService::new(Arc::new(SqliteGoalRepository::new(pool.clone())));
    let goal = service
        .create(OWNER, None, at(1), "Plant", Presentation::default(), 0)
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
    let history = service.activity(OWNER, id, page).await?;
    assert_eq!(history.total, 3);
    let items = history.items;
    assert_eq!(items[0].action, ActivityAction::Created);
    assert_eq!(items[0].occurred_at, at(1));
    assert_eq!(items[1].action, ActivityAction::Updated);
    assert_eq!(items[1].changed_fields, ["color", "order"]);
    assert_eq!(items[2].action, ActivityAction::Deleted);
    assert_eq!(items[2].changed_fields, ["deletedAt"]);
    assert!(items.iter().all(|entry| entry.user_id == OWNER));
    assert_eq!(
        service
            .activity(OTHER_OWNER, id, page)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    for offset in 0..4 {
        let result = service
            .activity(OWNER, id, PaginationOptions { limit: 1, offset })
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
        query("INSERT OR REPLACE INTO record_activity SELECT * FROM record_activity")
            .execute(&pool)
            .await
            .is_err()
    );
    assert_eq!(service.activity(OWNER, id, page).await?.items, items);
    Ok(())
}
