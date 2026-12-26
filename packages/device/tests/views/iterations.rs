use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, FieldType, FieldValue, GoalService, Iteration, PaginationOptions, Priority,
    ProjectField, ProjectFields, ProjectService, ProjectView, Record, TaskDetails, TaskStatus,
    ViewFilter, ViewLayout, ViewRepository, WorkFields, WorkHeader, WorkParent,
};
use milestones_device::Store as Device;
use milestones_device::rows::{FieldRow, ViewRow, WorkRow};
use uuid::Uuid;

#[tokio::test]
async fn iteration_progress_uses_defined_cycles_and_the_full_saved_filter() -> DomainResult<()> {
    let device = Device::default();
    let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
    let projects = ProjectService::new(
        Arc::new(device.clone()),
        Arc::new(GoalService::new(Arc::new(device.clone()))),
    );
    let project = projects
        .create_with_layout(
            owner,
            None,
            Timestamp::UNIX_EPOCH,
            None,
            ProjectFields {
                title: "Work".into(),
                ..ProjectFields::default()
            },
            ViewLayout::Table,
        )
        .await?;
    let project_id = project.id();
    let views = device.clone();
    let saved = views
        .list(owner, project_id, PaginationOptions::default())
        .await?
        .items
        .into_iter()
        .find(|view| view.layout() == ViewLayout::Table)
        .expect("Table");
    let view = saved.id();
    let at = Timestamp::UNIX_EPOCH;
    let view_row = ViewRow {
        view: ProjectView::restore(
            *saved.record(),
            project_id,
            saved.title(),
            ViewLayout::Table,
            "priority:high",
            saved.sort().clone(),
            saved.order(),
        )?,
        limits: vec![],
    };
    let bytes = serde_json::to_vec(&view_row).expect("fixture view");
    device.load([("view", view, Some(bytes.as_slice()))])?;
    let field = Uuid::now_v7();
    let current = Uuid::now_v7();
    let empty = Uuid::now_v7();
    let rows = [(current, 1, 1, 7), (empty, 2, 9, 15)].map(|(id, ordinal, start, end)| Iteration {
        id,
        ordinal,
        first_date: jiff::civil::date(2026, 3, start),
        last_date: jiff::civil::date(2026, 3, end),
        duration_days: 7,
        name: None,
    });
    let row = FieldRow {
        field: ProjectField::restore(
            Record::new(owner, Some(field), at)?,
            project_id,
            "Cycle",
            FieldType::Iteration,
            None,
            0,
        )?,
        options: vec![],
        retired: vec![],
        iterations: Vec::from(rows),
        schedule: None,
    };
    let bytes = serde_json::to_vec(&row).expect("fixture field");
    device.load([("field", field, Some(bytes.as_slice()))])?;

    for (status, priority, deleted) in [
        (TaskStatus::Done, Priority::High, false),
        (TaskStatus::Todo, Priority::High, false),
        (TaskStatus::Done, Priority::Low, false),
        (TaskStatus::Done, Priority::High, true),
    ] {
        let task = Uuid::now_v7();
        let data = Record::restore(owner, task, at, at, 1, deleted.then_some(at))?;
        let row = WorkRow {
            parent: WorkParent::Project(project_id),
            item: WorkHeader::restore(
                data,
                WorkFields {
                    title: "Work".into(),
                    details: TaskDetails {
                        priority,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                status,
            )?,
            links: Default::default(),
            values: [(field, FieldValue::Iteration(current))].into(),
            ranks: Default::default(),
        };
        let bytes = serde_json::to_vec(&row).expect("fixture work");
        device.load([("work", task, Some(bytes.as_slice()))])?;
    }
    let today = jiff::civil::date(2026, 3, 5);
    let read = |account, filter, offset| {
        views.iteration_progress(
            account,
            project_id,
            view,
            filter,
            PaginationOptions { limit: 1, offset },
        )
    };
    let (revision, newest) = read(owner, ViewFilter::parse(None, today, Uuid::nil())?, 0).await?;
    assert_eq!(revision, saved.record().revision());
    assert_eq!(newest.total, 2);
    assert_eq!(newest.items[0].iteration.id, empty);
    assert_eq!((newest.items[0].planned, newest.items[0].done), (0, 0));
    let (_, saved_only) = read(owner, ViewFilter::parse(None, today, Uuid::nil())?, 1).await?;
    assert_eq!(saved_only.items[0].iteration.id, current);
    assert_eq!(
        (saved_only.items[0].planned, saved_only.items[0].done),
        (2, 1)
    );
    let (_, override_all) =
        read(owner, ViewFilter::parse(Some(""), today, Uuid::nil())?, 1).await?;
    assert_eq!(
        (override_all.items[0].planned, override_all.items[0].done),
        (3, 2)
    );
    assert!(
        read(other, ViewFilter::parse(None, today, Uuid::nil())?, 0)
            .await
            .is_err()
    );
    Ok(())
}
