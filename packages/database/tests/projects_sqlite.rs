use std::path::PathBuf;
use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    ActivityAction, DomainResult, Edit, Goal, GoalService, PaginationOptions, Presentation,
    ProjectCounts, ProjectFields, ProjectHeader, ProjectPatch, ProjectScope, ProjectService,
    ProjectStatus, Schedule,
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

async fn connect(options: SqliteConnectOptions) -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options.foreign_keys(true))
        .await?;
    assert_eq!(
        query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await?,
        1
    );
    Ok(pool)
}

async fn database() -> Result<SqlitePool, Box<dyn std::error::Error>> {
    let pool = connect(SqliteConnectOptions::new().in_memory(true)).await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    Ok(pool)
}

fn at(microseconds: i64) -> Timestamp {
    Timestamp::from_microsecond(microseconds).expect("valid fixture timestamp")
}

fn edit(project: &ProjectHeader, microseconds: i64) -> Edit {
    Edit {
        owner: project.record().owner(),
        id: project.id(),
        expected_revision: project.record().revision(),
        at: at(microseconds),
    }
}

fn goal_service(pool: &SqlitePool) -> GoalService {
    GoalService::new(Arc::new(SqliteGoalRepository::new(pool.clone())))
}

async fn goal(service: &GoalService, owner: Uuid, title: &str) -> DomainResult<Goal> {
    service
        .create(owner, None, at(0), title, Presentation::default(), 0)
        .await
}

fn project_service(pool: &SqlitePool) -> ProjectService {
    ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        Arc::new(goal_service(pool)),
    )
}

fn fields(title: &str) -> ProjectFields {
    ProjectFields {
        title: title.into(),
        ..ProjectFields::default()
    }
}

async fn project(
    service: &ProjectService,
    owner: Uuid,
    goal: Option<&Goal>,
    title: &str,
) -> DomainResult<ProjectHeader> {
    service
        .create(owner, None, at(0), goal.map(Goal::id), fields(title))
        .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::FromRow)]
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

async fn insert_record(
    pool: &SqlitePool,
    owner: Uuid,
    kind: &str,
    lifecycle: Lifecycle,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    query(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at, deleted_at, revision)
         VALUES (?, ?, ?, 0, ?, ?, ?)",
    )
    .bind(id)
    .bind(owner)
    .bind(kind)
    .bind(lifecycle.updated_at)
    .bind(lifecycle.deleted_at)
    .bind(lifecycle.revision)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn insert_work(
    pool: &SqlitePool,
    project: Uuid,
    parent: Option<Uuid>,
    status: &str,
    lifecycle: Lifecycle,
) -> Result<Uuid, sqlx::Error> {
    let kind = if parent.is_some() { "subtask" } else { "task" };
    let id = insert_record(pool, OWNER, kind, lifecycle).await?;
    query(
        "INSERT INTO work_items (id, owner_id, kind, project_id, parent_id, title, title_key, status)
         VALUES (?, ?, ?, ?, ?, 'Exercise', 'exercise', ?)",
    )
    .bind(id)
    .bind(OWNER)
    .bind(kind)
    .bind(project)
    .bind(parent)
    .bind(status)
    .execute(pool)
    .await?;
    Ok(id)
}

const NEW: Lifecycle = Lifecycle {
    revision: 1,
    updated_at: 0,
    deleted_at: None,
};

#[tokio::test]
async fn sqlite_projects_round_trip_metadata_and_skip_no_op_revisions() -> TestResult {
    let pool = database().await?;
    let goals = goal_service(&pool);
    let projects = project_service(&pool);
    let health = goal(&goals, OWNER, "Health").await?;
    let rich = ProjectFields {
        title: "Physical Health 🏃".into(),
        presentation: Presentation {
            description: "Keep a **steady** exercise routine.".into(),
            icon: "heart".into(),
            color: Some([0, 128, 255]),
        },
        readme: "# Schedule\n- Run on Tuesdays\n- Stretch on Thursdays".into(),
        schedule: Schedule::new(Some(date(1, 1, 1)), Some(date(9999, 12, 31)))?,
        archived: false,
    };
    let id = Uuid::now_v7();
    let created = projects
        .create(OWNER, Some(id), at(-3), Some(health.id()), rich.clone())
        .await?;
    assert_eq!(created.id(), id);
    assert_eq!(created.record().created_at(), at(-3));
    assert_eq!(created.record().revision(), 1);
    assert_eq!(created.status(), ProjectStatus::Open);
    let stored = projects.get(OWNER, id).await?;
    assert_eq!(stored.fields(), &rich);
    assert_eq!(stored.goal_id(), Some(health.id()));
    assert_eq!(stored.record(), created.record());

    let no_op = projects
        .update(
            edit(&stored, 1),
            ProjectPatch {
                title: Some(format!(" {} ", rich.title)),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(no_op, stored);
    assert_eq!(
        lifecycle(&pool, id).await?,
        Lifecycle {
            updated_at: -3,
            ..NEW
        }
    );
    assert_eq!(
        projects
            .update(
                edit(&stored, 1),
                ProjectPatch {
                    status: Some(ProjectStatus::Completed),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err()
            .code(),
        "PROJECT_COMPLETION"
    );

    let leap_day = date(2028, 2, 29);
    let mut current = stored;
    for (time, start, end) in [
        (2, Some(leap_day), None),
        (3, None, Some(leap_day)),
        (4, Some(leap_day), Some(leap_day)),
        (5, None, None),
    ] {
        let updated = ProjectFields {
            schedule: Schedule::new(start, end)?,
            archived: true,
            ..rich.clone()
        };
        let previous_revision = current.record().revision();
        current = projects
            .update(
                edit(&current, time),
                ProjectPatch {
                    goal_id: Some(None),
                    start: Some(start),
                    end: Some(end),
                    archived: Some(true),
                    status: Some(ProjectStatus::InProgress),
                    ..Default::default()
                },
            )
            .await?;
        let stored = projects.get(OWNER, id).await?;
        assert_eq!(stored.fields(), &updated);
        assert_eq!(stored.record().revision(), previous_revision + 1);
        assert_eq!(stored.status(), ProjectStatus::InProgress);
        assert_eq!(stored.goal_id(), None);
    }
    assert_eq!(
        projects
            .update(
                edit(&created, 6),
                ProjectPatch {
                    goal_id: Some(Some(Uuid::now_v7())),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(projects.get(OWNER, id).await?.record(), current.record());
    let page = PaginationOptions {
        limit: 2,
        offset: 1,
    };
    let history = projects.activity(OWNER, id, page).await?;
    assert_eq!(history.total, 5);
    assert_eq!(history.items.len(), 2);
    let entry = &history.items[0];
    assert_eq!(entry.action, ActivityAction::Updated);
    assert_eq!(entry.user_id, OWNER);
    assert_eq!(entry.revision, 2);
    assert_eq!(entry.occurred_at, at(2));
    assert_eq!(
        entry.changed_fields,
        ["goalId", "start", "end", "archived", "status"]
    );
    assert_eq!(history.items[1].changed_fields, ["start", "end"]);
    for (user, item) in [(OTHER_OWNER, id), (OWNER, health.id())] {
        assert_eq!(
            projects
                .activity(user, item, page)
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
    }
    assert!(Schedule::new(Some(date(0, 12, 31)), None).is_err());
    assert!(Schedule::new(Some(date(2028, 3, 1)), Some(leap_day)).is_err());
    Ok(())
}

#[tokio::test]
async fn sqlite_project_pages_and_distinct_goal_counts_respect_owner_scope_and_archive()
-> TestResult {
    let pool = database().await?;
    let goals = goal_service(&pool);
    let projects = project_service(&pool);
    let health = goal(&goals, OWNER, "Health").await?;
    let learning = goal(&goals, OWNER, "Learning").await?;
    let foreign = goal(&goals, OTHER_OWNER, "Health").await?;
    let open = project(&projects, OWNER, Some(&health), "Exercise").await?;
    let active = project(&projects, OWNER, Some(&health), "Exercise").await?;
    projects
        .update(
            edit(&active, 1),
            ProjectPatch {
                status: Some(ProjectStatus::InProgress),
                ..Default::default()
            },
        )
        .await?;
    let done = project(&projects, OWNER, Some(&health), "Exercise").await?;
    insert_work(&pool, done.id(), None, "done", NEW).await?;
    insert_work(&pool, done.id(), None, "done", NEW).await?;
    query("UPDATE projects SET status = 'completed' WHERE id = ?")
        .bind(done.id())
        .execute(&pool)
        .await?;
    let archived = projects
        .create(
            OWNER,
            None,
            at(0),
            Some(health.id()),
            ProjectFields {
                archived: true,
                ..fields("Archived")
            },
        )
        .await?;
    let deleted = project(&projects, OWNER, Some(&health), "Deleted").await?;
    projects.delete(edit(&deleted, 2)).await?;
    let displaced = project(&projects, OWNER, Some(&learning), "Language course").await?;
    let unassigned = project(&projects, OWNER, None, "Weekly review").await?;
    let private = project(&projects, OTHER_OWNER, Some(&foreign), "Exercise").await?;

    assert_eq!(
        projects.counts(OWNER, health.id()).await?,
        ProjectCounts {
            open: 1,
            in_progress: 1,
            completed: 1
        }
    );
    assert_eq!(
        projects.counts(OWNER, learning.id()).await?,
        ProjectCounts {
            open: 1,
            ..ProjectCounts::default()
        }
    );
    assert_eq!(
        projects
            .counts(OTHER_OWNER, health.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        projects
            .get(OTHER_OWNER, open.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert!(
        project(&projects, OWNER, Some(&foreign), "Invalid")
            .await
            .is_err()
    );
    assert!(
        projects
            .update(
                edit(&open, 3),
                ProjectPatch {
                    goal_id: Some(Some(foreign.id())),
                    ..Default::default()
                }
            )
            .await
            .is_err()
    );

    let all = projects
        .list(
            OWNER,
            ProjectScope::All,
            false,
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(all.total, 5);
    let mut ids: Vec<_> = all.items.iter().map(ProjectHeader::id).collect();
    ids.sort_unstable();
    let mut expected = [
        open.id(),
        active.id(),
        done.id(),
        displaced.id(),
        unassigned.id(),
    ];
    expected.sort_unstable();
    assert_eq!(ids, expected);
    let mut paged = Vec::new();
    for offset in 0..4 {
        let page = projects
            .list(
                OWNER,
                ProjectScope::Goal(health.id()),
                false,
                PaginationOptions { limit: 1, offset },
            )
            .await?;
        assert_eq!(page.total, 3);
        paged.extend(page.items.iter().map(ProjectHeader::id));
    }
    let mut expected = [open.id(), active.id(), done.id()];
    expected.sort_unstable();
    assert_eq!(paged, expected);

    let archive = projects
        .list(
            OWNER,
            ProjectScope::Goal(health.id()),
            true,
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(archive.total, 1);
    assert_eq!(archive.items[0].id(), archived.id());
    let loose = projects
        .list(
            OWNER,
            ProjectScope::Unassigned,
            false,
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(loose.total, 1);
    assert_eq!(loose.items[0].id(), unassigned.id());
    let foreign_page = projects
        .list(
            OTHER_OWNER,
            ProjectScope::All,
            false,
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(foreign_page.total, 1);
    assert_eq!(foreign_page.items[0].id(), private.id());

    projects
        .update(
            edit(&open, 4),
            ProjectPatch {
                goal_id: Some(Some(learning.id())),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(projects.counts(OWNER, health.id()).await?.open, 0);
    assert_eq!(projects.counts(OWNER, learning.id()).await?.open, 2);
    let disposable = goal(&goals, OWNER, "Deleted goal").await?;
    goals
        .delete(Edit {
            owner: OWNER,
            id: disposable.id(),
            expected_revision: 1,
            at: at(5),
        })
        .await?;
    assert_eq!(
        project(&projects, OWNER, Some(&disposable), "Stale parent")
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        projects
            .update(
                edit(&unassigned, 6),
                ProjectPatch {
                    goal_id: Some(Some(disposable.id())),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(projects.get(OWNER, unassigned.id()).await?, unassigned);
    assert_eq!(
        projects
            .counts(OWNER, disposable.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_project_deletion_tombstones_live_descendants_and_leaves_other_rows_alone()
-> TestResult {
    let pool = database().await?;
    let projects = project_service(&pool);
    let run = project(&projects, OWNER, None, "Run").await?;
    let unrelated = project(&projects, OWNER, None, "Garden").await?;
    let task = insert_work(&pool, run.id(), None, "todo", NEW).await?;
    let subtask = insert_work(
        &pool,
        run.id(),
        Some(task),
        "done",
        Lifecycle { revision: 3, ..NEW },
    )
    .await?;
    let deleted_before = Lifecycle {
        revision: 2,
        updated_at: 2,
        deleted_at: Some(2),
    };
    let already_deleted = insert_work(&pool, run.id(), Some(task), "done", deleted_before).await?;
    let other_task = insert_work(&pool, unrelated.id(), None, "todo", NEW).await?;

    assert!(
        projects
            .delete(Edit {
                owner: OTHER_OWNER,
                ..edit(&run, 3)
            })
            .await
            .is_err()
    );
    assert_eq!(lifecycle(&pool, task).await?, NEW);
    projects.delete(edit(&run, 5)).await?;
    let history = projects
        .activity(OWNER, run.id(), PaginationOptions::default())
        .await?;
    assert_eq!(history.total, 2);
    assert_eq!(history.items[0].action, ActivityAction::Created);
    assert_eq!(history.items[1].action, ActivityAction::Deleted);
    assert_eq!(history.items[1].changed_fields, ["deletedAt"]);
    assert_eq!(
        projects.get(OWNER, run.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    for (id, revision) in [(run.id(), 2), (task, 2), (subtask, 4)] {
        assert_eq!(
            lifecycle(&pool, id).await?,
            Lifecycle {
                revision,
                updated_at: 5,
                deleted_at: Some(5)
            }
        );
    }
    assert_eq!(lifecycle(&pool, already_deleted).await?, deleted_before);
    assert_eq!(lifecycle(&pool, other_task).await?, NEW);
    assert_eq!(
        projects
            .get(OWNER, unrelated.id())
            .await?
            .record()
            .revision(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_project_deletion_rolls_back_when_a_live_descendant_cannot_advance() -> TestResult {
    let pool = database().await?;
    let projects = project_service(&pool);
    for (revision, updated_at) in [(i64::MAX, 0), (1, 10)] {
        let run = project(&projects, OWNER, None, "Run").await?;
        let task = insert_work(&pool, run.id(), None, "todo", NEW).await?;
        let unsafe_edit = Lifecycle {
            revision,
            updated_at,
            deleted_at: None,
        };
        let subtask = insert_work(&pool, run.id(), Some(task), "todo", unsafe_edit).await?;
        assert!(projects.delete(edit(&run, 5)).await.is_err());
        assert_eq!(
            projects
                .activity(OWNER, run.id(), PaginationOptions::default())
                .await?
                .total,
            1
        );
        assert_eq!(projects.get(OWNER, run.id()).await?.record(), run.record());
        assert_eq!(lifecycle(&pool, run.id()).await?, NEW);
        assert_eq!(lifecycle(&pool, task).await?, NEW);
        assert_eq!(lifecycle(&pool, subtask).await?, unsafe_edit);
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_goal_deletion_and_project_link_cannot_leave_a_tombstoned_parent() -> TestResult {
    let path = std::env::temp_dir().join(format!("milestones-project-link-{}", Uuid::now_v7()));
    std::fs::create_dir(&path)?;
    let directory = TestDirectory(path);
    let options = SqliteConnectOptions::new().filename(directory.0.join("projects.sqlite"));
    let goal_pool = connect(options.clone().create_if_missing(true)).await?;
    SQLITE_MIGRATOR.run(&goal_pool).await?;
    let project_pool = connect(options).await?;
    let goals = goal_service(&goal_pool);
    let projects = project_service(&project_pool);
    let health = goal(&goals, OWNER, "Health").await?;
    let run = project(&projects, OWNER, None, "Run").await?;

    let (deletion, link) = tokio::join!(
        goals.delete(Edit {
            owner: OWNER,
            id: health.id(),
            expected_revision: 1,
            at: at(10)
        }),
        projects.update(
            edit(&run, 5),
            ProjectPatch {
                goal_id: Some(Some(health.id())),
                ..Default::default()
            }
        ),
    );
    deletion?;
    let stored = projects.get(OWNER, run.id()).await?;
    assert_eq!(stored.goal_id(), None);
    match link {
        Ok(linked) => {
            assert_eq!(linked.goal_id(), Some(health.id()));
            assert_eq!(stored.record().revision(), 3);
            assert_eq!(stored.record().updated_at(), at(10));
        }
        Err(error) => {
            assert_eq!(error.code(), "ENTITY_NOT_FOUND");
            assert_eq!(stored.record(), run.record());
        }
    }
    assert_eq!(
        goals.get(OWNER, health.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    goal_pool.close().await;
    project_pool.close().await;
    Ok(())
}
