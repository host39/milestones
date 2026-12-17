#[path = "views/board.rs"]
mod board;
mod common;
#[path = "views/roadmap.rs"]
mod roadmap;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, FieldService, GoalService, NewView, PaginationOptions, ProjectFields,
    ProjectHeader, ProjectPatch, ProjectService, ProjectStatus, ProjectView, Record, ViewChange,
    ViewLayout, ViewPatch, ViewService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgFieldRepository, PgGoalRepository, PgProjectRepository, PgViewRepository,
    SqliteFieldRepository, SqliteGoalRepository, SqliteProjectRepository, SqliteViewRepository,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{PgPool, query, query_scalar};
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn edit(record: &Record, second: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: Timestamp::from_second(second).expect("valid fixture time"),
    }
}

fn input() -> NewView {
    NewView {
        title: " Weekly ".into(),
        layout: ViewLayout::Table,
        filter: " due:<@today+7d ".into(),
        sort: Default::default(),
        order: None,
    }
}

fn update(order: Option<u32>) -> ViewChange {
    ViewChange::Update(ViewPatch {
        title: Some("Week".into()),
        layout: Some(ViewLayout::Roadmap),
        filter: None,
        order,
        ..ViewPatch::default()
    })
}

async fn project(projects: &ProjectService, owner: Uuid) -> DomainResult<ProjectHeader> {
    projects
        .create_with_layout(
            owner,
            None,
            Timestamp::UNIX_EPOCH,
            None,
            ProjectFields {
                title: "Garden".into(),
                ..ProjectFields::default()
            },
            ViewLayout::Board,
        )
        .await
}

async fn lifecycle(
    projects: &ProjectService,
    views: &ViewService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<Uuid> {
    let parent = project(projects, owner).await?;
    let id = parent.id();
    check_defaults(views, owner, other, id).await?;
    let (current, view) = check_creation(projects, views, parent).await?;
    let changed = check_revisions(projects, views, current, view).await?;
    let (current, moved) = check_order(projects, views, changed).await?;
    check_archive(projects, views, current, moved).await?;
    Ok(id)
}

async fn check_defaults(
    views: &ViewService,
    owner: Uuid,
    other: Uuid,
    id: Uuid,
) -> DomainResult<()> {
    let defaults = views.list(owner, id, PaginationOptions::default()).await?;
    assert_eq!(defaults.total, 3);
    assert!(defaults.items.iter().all(|view| view.filter().is_empty()));
    assert_eq!(defaults.items[0].layout(), ViewLayout::Board);
    assert_eq!(defaults.items[1].title(), "Table");
    assert_eq!(defaults.items[2].order(), 2);
    assert_eq!(
        views
            .list(other, id, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

async fn check_creation(
    projects: &ProjectService,
    views: &ViewService,
    parent: ProjectHeader,
) -> DomainResult<(ProjectHeader, ProjectView)> {
    let owner = parent.record().owner();
    let id = parent.id();
    let link = Uuid::now_v7();
    let create = edit(parent.record(), 1);
    let view = views.create(create, Some(link), input()).await?;
    assert_eq!(view.id(), link);
    assert_eq!(view.project_id(), id);
    assert_eq!(view.title(), "Weekly");
    assert_eq!(view.filter(), "due:<@today+7d");
    assert_eq!(views.get(owner, id, link).await?, view);
    assert_eq!(view.order(), 3);
    assert_eq!(
        views
            .create(create, None, input())
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 2);
    let history = projects
        .activity(owner, id, PaginationOptions::default())
        .await?;
    assert_eq!(history.total, 2);
    assert_eq!(history.items[1].changed_fields, ["views"]);
    assert_eq!(history.items[1].user_id, owner);
    assert_eq!(
        views
            .create(edit(current.record(), 2), Some(link), input())
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    let other_project = project(projects, owner).await?;
    assert_eq!(
        views
            .change(
                other_project.id(),
                edit(view.record(), 2),
                ViewChange::Delete
            )
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok((current, view))
}

async fn check_revisions(
    projects: &ProjectService,
    views: &ViewService,
    current: ProjectHeader,
    view: ProjectView,
) -> DomainResult<ProjectView> {
    let owner = current.record().owner();
    let id = current.id();
    let changed = views
        .change(id, edit(view.record(), 2), update(None))
        .await?;
    assert_eq!(changed.record().revision(), 2);
    assert_eq!(changed.layout(), ViewLayout::Roadmap);
    assert_eq!(changed.filter(), view.filter());
    assert_eq!(projects.get(owner, id).await?, current);
    assert_eq!(
        views
            .change(id, edit(view.record(), 3), update(None))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(
        views
            .change(id, edit(changed.record(), 3), update(Some(3)))
            .await?,
        changed
    );
    assert_eq!(projects.get(owner, id).await?, current);
    Ok(changed)
}

async fn check_order(
    projects: &ProjectService,
    views: &ViewService,
    changed: ProjectView,
) -> DomainResult<(ProjectHeader, ProjectView)> {
    let owner = changed.record().owner();
    let id = changed.project_id();
    let moved = views
        .change(id, edit(changed.record(), 4), update(Some(0)))
        .await?;
    assert_eq!(moved.record().revision(), 3);
    let page = views
        .list(
            owner,
            id,
            PaginationOptions {
                limit: 2,
                offset: 0,
            },
        )
        .await?;
    assert_eq!(page.total, 4);
    assert_eq!(page.items[0].order(), 0);
    assert_eq!(page.items[1].order(), 0);
    assert!(page.items[0].id() < page.items[1].id());
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 3);
    assert_eq!(current.status(), ProjectStatus::Open);
    Ok((current, moved))
}

async fn check_archive(
    projects: &ProjectService,
    views: &ViewService,
    current: ProjectHeader,
    moved: ProjectView,
) -> DomainResult<()> {
    let owner = current.record().owner();
    let id = current.id();
    let link = moved.id();
    let archived = projects
        .update(
            edit(current.record(), 5),
            ProjectPatch {
                archived: Some(true),
                ..ProjectPatch::default()
            },
        )
        .await?;
    assert_eq!(views.get(owner, id, link).await?, moved);
    assert_eq!(
        views
            .create(edit(archived.record(), 6), None, input())
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    for change in [update(Some(4)), ViewChange::Delete] {
        assert_eq!(
            views
                .change(id, edit(moved.record(), 6), change)
                .await
                .unwrap_err()
                .code(),
            "PROJECT_ARCHIVED"
        );
    }
    assert_eq!(views.get(owner, id, link).await?, moved);
    projects.delete(edit(archived.record(), 7)).await?;
    assert_eq!(
        views.get(owner, id, link).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        views
            .list(owner, id, PaginationOptions::default())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

async fn competing_deletes(
    projects: &ProjectService,
    views: &ViewService,
    owner: Uuid,
) -> DomainResult<()> {
    let project = project(projects, owner).await?;
    let id = project.id();
    let page = views.list(owner, id, PaginationOptions::default()).await?;
    let first = &page.items[0];
    let tombstone = views
        .change(id, edit(first.record(), 1), ViewChange::Delete)
        .await?;
    assert!(tombstone.record().is_deleted());
    let (left, right) = tokio::join!(
        views.change(id, edit(page.items[1].record(), 2), ViewChange::Delete),
        views.change(id, edit(page.items[2].record(), 2), ViewChange::Delete),
    );
    let failure = match (left, right) {
        (Ok(_), Err(error)) | (Err(error), Ok(_)) => error,
        result => panic!("expected exactly one successful deletion, got {result:?}"),
    };
    assert_eq!(failure.code(), "LAST_VIEW");
    assert_eq!(
        views
            .list(owner, id, PaginationOptions::default())
            .await?
            .total,
        1
    );
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 3);
    assert_eq!(
        views
            .create(edit(current.record(), 3), Some(first.id()), input())
            .await
            .unwrap_err()
            .code(),
        "DUPLICATE_ID"
    );
    Ok(())
}

const DELETED: &str = "SELECT COUNT(*) FROM project_views JOIN records USING(owner_id,id,kind)
    WHERE project_id = $1 AND deleted_at = 7000000";

#[tokio::test]
async fn sqlite_views_are_atomic_and_scoped() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let owner = Uuid::from_u128(1);
    let projects = ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
            pool.clone(),
        )))),
    );
    let views = ViewService::new(Arc::new(SqliteViewRepository::new(pool.clone())));
    let fields = FieldService::new(Arc::new(SqliteFieldRepository::new(pool.clone())));
    board::verify(&projects, &views, &fields, owner, Uuid::from_u128(2)).await?;
    roadmap::verify(&projects, &views, &fields, owner, Uuid::from_u128(2)).await?;
    let deleted = lifecycle(&projects, &views, owner, Uuid::from_u128(2)).await?;
    assert_eq!(
        query_scalar::<_, i64>(DELETED)
            .bind(deleted)
            .fetch_one(&pool)
            .await?,
        4
    );
    competing_deletes(&projects, &views, owner).await?;
    let parent = project(&projects, owner).await?;
    let list = views
        .list(owner, parent.id(), PaginationOptions::default())
        .await?;
    query("UPDATE records SET revision = $1 WHERE id = $2")
        .bind(i64::MAX)
        .bind(list.items[1].id())
        .execute(&pool)
        .await?;
    assert_eq!(
        projects
            .delete(edit(parent.record(), 7))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(projects.get(owner, parent.id()).await?, parent);
    assert_eq!(
        views
            .list(owner, parent.id(), PaginationOptions::default())
            .await?
            .total,
        3
    );
    query(
        "CREATE TRIGGER fail_defaults BEFORE INSERT ON project_views WHEN NEW.sort_order = 1
        BEGIN SELECT RAISE(ABORT, 'injected failure'); END",
    )
    .execute(&pool)
    .await?;
    let count = || query_scalar::<_, i64>("SELECT COUNT(*) FROM records").fetch_one(&pool);
    let before = count().await?;
    assert!(project(&projects, owner).await.is_err());
    assert_eq!(count().await?, before);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_views_serialize_concurrent_deletions(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let views = ViewService::new(Arc::new(PgViewRepository::new(pool.clone())));
    let fields = FieldService::new(Arc::new(PgFieldRepository::new(pool.clone())));
    board::verify(&projects, &views, &fields, owner, other).await?;
    roadmap::verify(&projects, &views, &fields, owner, other).await?;
    let deleted = lifecycle(&projects, &views, owner, other).await?;
    assert_eq!(
        query_scalar::<_, i64>(DELETED)
            .bind(deleted)
            .fetch_one(&pool)
            .await?,
        4
    );
    competing_deletes(&projects, &views, owner).await?;
    Ok(())
}
