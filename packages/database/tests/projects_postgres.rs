//! Each test runs against a private database on the disposable PostgreSQL test service.

mod common;

use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    ActivityAction, DomainResult, Edit, Goal, GoalService, PaginationOptions, Presentation,
    ProjectCounts, ProjectFields, ProjectFilter, ProjectHeader, ProjectPatch, ProjectRepository,
    ProjectScope, ProjectService, ProjectStatus, Record, Schedule, ViewLayout,
};
use milestones_database::repositories::{PgGoalRepository, PgProjectRepository};
use sqlx::{PgPool, query, query_as};
use uuid::Uuid;

use crate::common::{TestResult, owners};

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

fn service(pool: &PgPool) -> ProjectService {
    ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    )
}

async fn goal(pool: &PgPool, owner: Uuid) -> DomainResult<Goal> {
    GoalService::new(Arc::new(PgGoalRepository::new(pool.clone())))
        .create(owner, None, at(0), "Health", Presentation::default(), 0)
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn metadata_pages_and_counts_preserve_scope_and_calendar_days(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let projects = service(&pool);
    let goal = goal(&pool, owner).await?;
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn project_writes_require_open_creation_and_matching_parent_and_revision(
    pool: PgPool,
) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let repo = PgProjectRepository::new(pool.clone());
    let record = Record::new(owner, None, at(0))?;
    for status in [ProjectStatus::InProgress, ProjectStatus::Completed] {
        let invalid = ProjectHeader::restore(record, None, fields("Bad"), status)?;
        assert!(
            repo.create(owner, &invalid, ViewLayout::Table)
                .await
                .is_err()
        );
    }
    let old = goal(&pool, owner).await?;
    let new = goal(&pool, owner).await?;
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn deleting_a_goal_serializes_with_linking_a_project(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let goals = GoalService::new(Arc::new(PgGoalRepository::new(pool.clone())));
    let projects = service(&pool);
    let goal = goal(&pool, owner).await?;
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
    let rejected = PgProjectRepository::new(pool)
        .create(owner, &stale, ViewLayout::Table)
        .await;
    assert_eq!(rejected.unwrap_err().code(), "ENTITY_NOT_FOUND");
    Ok(())
}

async fn child(
    pool: &PgPool,
    project: &ProjectHeader,
    parent: Option<Uuid>,
    updated: i64,
    deleted: bool,
) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    query(
        "WITH child AS (
           INSERT INTO records (id, owner_id, kind, created_at, updated_at, deleted_at)
           VALUES ($1,$2,$3,0,$4,$5) RETURNING id,owner_id,kind
         )
         INSERT INTO work_items (id, owner_id, kind, project_id, parent_id, title, title_key)
         SELECT id, owner_id, kind, $6, $7, 'Work', 'work' FROM child",
    )
    .bind(id)
    .bind(project.record().owner())
    .bind(if parent.is_some() { "subtask" } else { "task" })
    .bind(updated)
    .bind(deleted.then_some(updated))
    .bind(project.id())
    .bind(parent)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn state(pool: &PgPool, id: Uuid) -> sqlx::Result<(i64, i64, Option<i64>)> {
    query_as("SELECT revision,updated_at,deleted_at FROM records WHERE id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn cascade_rolls_back_newer_work_and_skips_existing_tombstones(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let projects = service(&pool);
    let goal = goal(&pool, owner).await?;
    let project = projects
        .create(owner, None, at(0), Some(goal.id()), fields("Race"))
        .await?;
    let task = child(&pool, &project, None, 1, false).await?;
    let leaf = child(&pool, &project, Some(task), 3, false).await?;
    let deleted = child(&pool, &project, Some(task), 1, true).await?;
    let failed = projects.delete(edit(project.record(), 2)).await;
    assert_eq!(failed.unwrap_err().code(), "STALE_REVISION");
    assert_eq!(projects.get(owner, project.id()).await?, project);
    assert_eq!(state(&pool, task).await?, (1, 1, None));
    assert_eq!(state(&pool, leaf).await?, (1, 3, None));
    assert_eq!(projects.counts(owner, goal.id()).await?.open, 1);
    assert_eq!(
        projects
            .activity(owner, project.id(), PaginationOptions::default())
            .await?
            .total,
        1
    );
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
    for id in [project.id(), task, leaf] {
        assert_eq!(state(&pool, id).await?, (2, 4, Some(4)));
    }
    assert_eq!(state(&pool, deleted).await?, (1, 1, Some(1)));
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
