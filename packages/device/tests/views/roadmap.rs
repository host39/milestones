use milestones_core::{
    DomainResult, FieldChange, FieldService, FieldType, PaginationOptions, ProjectPatch,
    ProjectService, ProjectView, ViewChange, ViewLayout, ViewPatch, ViewService,
};
use uuid::Uuid;

use crate::{board::field, edit, project};

fn dates(start: Option<Option<Uuid>>, end: Option<Option<Uuid>>) -> ViewChange {
    ViewChange::update(ViewPatch {
        roadmap_start_field_id: start,
        roadmap_end_field_id: end,
        ..ViewPatch::default()
    })
}

pub(super) async fn verify(
    projects: &ProjectService,
    views: &ViewService,
    fields: &FieldService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let id = project(projects, owner).await?.id();
    let private = project(projects, other).await?.id();
    let start = field(projects, fields, owner, id, FieldType::Date).await?;
    let end = field(projects, fields, owner, id, FieldType::Date).await?;
    let wrong = field(projects, fields, owner, id, FieldType::Text).await?;
    let removed = field(projects, fields, owner, id, FieldType::Date).await?;
    let foreign = field(projects, fields, other, private, FieldType::Date).await?;
    fields
        .change(
            id,
            edit(removed.record(), 2),
            FieldChange::Delete { task_count: 0 },
        )
        .await?;

    let defaults = views.list(owner, id, PaginationOptions::default()).await?;
    let roadmap = &defaults.items[2];
    assert_eq!(
        (
            roadmap.layout(),
            roadmap.roadmap_start_field_id(),
            roadmap.roadmap_end_field_id()
        ),
        (ViewLayout::Roadmap, None, None)
    );
    for (bad, code) in [
        (foreign.id(), "ENTITY_NOT_FOUND"),
        (removed.id(), "ENTITY_NOT_FOUND"),
        (wrong.id(), "VALIDATION_ERROR"),
    ] {
        let error = views
            .change(id, edit(roadmap.record(), 3), dates(Some(Some(bad)), None))
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
    }
    let next = change_dates(projects, views, id, roadmap, start.id(), end.id()).await?;
    clear_dates(projects, views, fields, next, end.id()).await
}

async fn change_dates(
    projects: &ProjectService,
    views: &ViewService,
    project: Uuid,
    roadmap: &ProjectView,
    start: Uuid,
    end: Uuid,
) -> DomainResult<ProjectView> {
    let owner = roadmap.record().owner();
    let previous = projects.get(owner, project).await?;
    let first = edit(roadmap.record(), 3);
    let selected = views
        .change(project, first, dates(Some(Some(start)), Some(Some(end))))
        .await?;
    assert_eq!(
        (
            selected.roadmap_start_field_id(),
            selected.roadmap_end_field_id()
        ),
        (Some(start), Some(end))
    );
    assert_eq!(selected.record().revision(), 2);
    assert_eq!(
        projects.get(owner, project).await?.record().revision(),
        previous.record().revision() + 1
    );
    let history = projects
        .activity(owner, project, PaginationOptions::default())
        .await?;
    assert_eq!(
        history
            .items
            .last()
            .expect("date source activity")
            .changed_fields,
        ["views"]
    );

    assert_eq!(
        views
            .change(project, first, dates(None, Some(Some(end))))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let point = views
        .change(
            project,
            edit(selected.record(), 4),
            dates(Some(Some(end)), None),
        )
        .await?;
    assert_eq!(
        (point.roadmap_start_field_id(), point.roadmap_end_field_id()),
        (Some(end), Some(end))
    );
    assert_eq!(
        views
            .change(
                project,
                edit(point.record(), 4),
                dates(Some(Some(end)), None)
            )
            .await?,
        point
    );
    Ok(point)
}

async fn clear_dates(
    projects: &ProjectService,
    views: &ViewService,
    fields: &FieldService,
    point: ProjectView,
    field: Uuid,
) -> DomainResult<()> {
    let id = point.project_id();
    let owner = point.record().owner();
    let field = fields.get(owner, id, field).await?;
    let cleared = views
        .change(id, edit(point.record(), 5), dates(Some(None), None))
        .await?;
    assert_eq!(
        (
            cleared.roadmap_start_field_id(),
            cleared.roadmap_end_field_id()
        ),
        (None, Some(field.id()))
    );
    assert_eq!(
        fields
            .change(
                id,
                edit(field.record(), 6),
                FieldChange::Delete { task_count: 0 }
            )
            .await
            .unwrap_err()
            .code(),
        "FIELD_IN_USE"
    );
    let table = views
        .change(
            id,
            edit(cleared.record(), 6),
            ViewChange::update(ViewPatch {
                layout: Some(ViewLayout::Table),
                ..ViewPatch::default()
            }),
        )
        .await?;
    assert_eq!(
        (table.roadmap_start_field_id(), table.roadmap_end_field_id()),
        (None, None)
    );
    let wrong_layout = views
        .change(
            id,
            edit(table.record(), 7),
            dates(None, Some(Some(field.id()))),
        )
        .await;
    assert_eq!(wrong_layout.unwrap_err().code(), "VALIDATION_ERROR");
    fields
        .change(
            id,
            edit(field.record(), 7),
            FieldChange::Delete { task_count: 0 },
        )
        .await?;
    let parent = projects.get(owner, id).await?;
    projects
        .update(
            edit(parent.record(), 8),
            ProjectPatch {
                archived: Some(true),
                ..ProjectPatch::default()
            },
        )
        .await?;
    assert_eq!(
        views
            .change(id, edit(table.record(), 9), dates(None, Some(None)))
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    Ok(())
}
