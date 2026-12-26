#[path = "views/board.rs"]
mod board;
#[path = "views/iterations.rs"]
mod iterations;
#[path = "views/roadmap.rs"]
mod roadmap;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, FieldService, GoalService, NewView, PaginationOptions, ProjectFields,
    ProjectHeader, ProjectPatch, ProjectService, ProjectStatus, ProjectView, Record, ViewChange,
    ViewLayout, ViewPatch, ViewService,
};
use milestones_device::Store as Device;
use milestones_device::rows::ViewRow;
use uuid::Uuid;

fn edit(record: &Record, second: i64) -> Edit {
    Edit {
        owner: record.owner(),
        actor: record.owner(),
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
    ViewChange::update(ViewPatch {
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

#[tokio::test]
async fn views_are_atomic_and_scoped() -> DomainResult<()> {
    let device = Device::default();
    let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
    let projects = ProjectService::new(
        Arc::new(device.clone()),
        Arc::new(GoalService::new(Arc::new(device.clone()))),
    );
    let views = ViewService::new(Arc::new(device.clone()));
    let fields = FieldService::new(Arc::new(device.clone()));
    board::verify(&projects, &views, &fields, owner, other).await?;
    roadmap::verify(&projects, &views, &fields, owner, other).await?;
    let deleted = lifecycle(&projects, &views, owner, other).await?;
    let removed = device
        .pending()?
        .into_iter()
        .filter(|change| change.kind == "view")
        .filter_map(|change| change.content)
        .map(|bytes| serde_json::from_slice::<ViewRow>(&bytes).expect("view fixture"))
        .filter(|row| {
            row.view.project_id() == deleted
                && row.view.record().deleted_at() == Some(Timestamp::from_second(7).unwrap())
        })
        .count();
    assert_eq!(removed, 4);
    competing_deletes(&projects, &views, owner).await?;
    let parent = project(&projects, owner).await?;
    let list = views
        .list(owner, parent.id(), PaginationOptions::default())
        .await?;
    let revised = &list.items[1];
    let content = device.content("view", revised.id())?.expect("fixture view");
    let mut row: ViewRow = serde_json::from_slice(&content.bytes).expect("fixture view");
    let old = row.view.record();
    let record = Record::restore(
        old.owner(),
        old.id(),
        old.created_at(),
        old.updated_at(),
        i64::MAX,
        None,
    )?;
    row.view = row.view.with_record(record);
    let bytes = serde_json::to_vec(&row).expect("fixture view");
    device.load([("view", revised.id(), Some(bytes.as_slice()))])?;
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
    device.confirm();
    let speculative = project(&projects, owner).await?;
    assert_eq!(
        views
            .list(owner, speculative.id(), PaginationOptions::default())
            .await?
            .total,
        3
    );
    device.revert();
    assert!(projects.get(owner, speculative.id()).await.is_err());
    assert!(
        views
            .list(owner, speculative.id(), PaginationOptions::default())
            .await
            .is_err()
    );
    Ok(())
}
