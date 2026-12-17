use milestones_core::{
    DomainResult, Edit, FieldChange, FieldService, FieldType, NewField, PaginationOptions,
    ProjectPatch, ProjectService, ProjectView, ViewChange, ViewLayout, ViewPatch, ViewService,
};
use uuid::Uuid;

use crate::{edit, project};

fn select(field: Option<Uuid>) -> ViewChange {
    ViewChange::Update(ViewPatch {
        board_column_field_id: Some(field),
        ..ViewPatch::default()
    })
}

pub(super) async fn field(
    projects: &ProjectService,
    fields: &FieldService,
    owner: Uuid,
    project: Uuid,
    field_type: FieldType,
) -> DomainResult<milestones_core::ProjectField> {
    let current = projects.get(owner, project).await?;
    fields
        .create(
            edit(current.record(), 1),
            NewField {
                title: format!("{field_type:?}"),
                field_type,
                unit: None,
                order: None,
            },
        )
        .await
}

pub(super) async fn verify(
    projects: &ProjectService,
    views: &ViewService,
    fields: &FieldService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let id = project(projects, owner).await?.id();
    let elsewhere = project(projects, owner).await?.id();
    let private = project(projects, other).await?.id();
    let wrong = field(projects, fields, owner, id, FieldType::Text).await?;
    let select_field = field(projects, fields, owner, id, FieldType::SingleSelect).await?;
    let iteration = field(projects, fields, owner, id, FieldType::Iteration).await?;
    let foreign_scope = field(projects, fields, owner, elsewhere, FieldType::SingleSelect).await?;
    let foreign_owner = field(projects, fields, other, private, FieldType::SingleSelect).await?;
    let defaults = views.list(owner, id, PaginationOptions::default()).await?;
    let board = &defaults.items[0];
    assert_eq!(board.board_column_field_id(), None);
    assert_invalid(
        views,
        id,
        board,
        [
            (wrong.id(), "VALIDATION_ERROR"),
            (foreign_scope.id(), "ENTITY_NOT_FOUND"),
            (foreign_owner.id(), "ENTITY_NOT_FOUND"),
        ],
    )
    .await?;
    assert_eq!(
        views
            .change(
                id,
                edit(defaults.items[1].record(), 2),
                select(Some(iteration.id()))
            )
            .await
            .unwrap_err()
            .code(),
        "VALIDATION_ERROR"
    );
    let chosen = views
        .change(id, edit(board.record(), 2), select(Some(select_field.id())))
        .await?;
    assert_eq!(chosen.board_column_field_id(), Some(select_field.id()));
    assert_eq!(chosen.record().revision(), 2);
    assert_eq!(
        fields
            .change(
                id,
                edit(select_field.record(), 3),
                FieldChange::Delete { task_count: 0 }
            )
            .await
            .unwrap_err()
            .code(),
        "FIELD_IN_USE"
    );
    let next = views
        .change(id, edit(chosen.record(), 3), select(Some(iteration.id())))
        .await?;
    check_relayout(projects, views, fields, next, iteration.id()).await
}

async fn assert_invalid(
    views: &ViewService,
    project: Uuid,
    board: &ProjectView,
    bad: [(Uuid, &str); 3],
) -> DomainResult<()> {
    for (id, code) in bad {
        assert_eq!(
            views
                .change(project, edit(board.record(), 2), select(Some(id)))
                .await
                .unwrap_err()
                .code(),
            code
        );
    }
    assert_eq!(
        views
            .get(board.record().owner(), project, board.id())
            .await?,
        *board
    );
    Ok(())
}

async fn check_relayout(
    projects: &ProjectService,
    views: &ViewService,
    fields: &FieldService,
    next: ProjectView,
    iteration: Uuid,
) -> DomainResult<()> {
    let owner = next.record().owner();
    let id = next.project_id();
    let current = edit(next.record(), 4);
    let stale = Edit {
        expected_revision: current.expected_revision - 1,
        ..current
    };
    assert_eq!(
        views
            .change(id, stale, select(Some(iteration)))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(
        views.change(id, current, select(Some(iteration))).await?,
        next
    );
    let table = views
        .change(
            id,
            current,
            ViewChange::Update(ViewPatch {
                layout: Some(ViewLayout::Table),
                ..ViewPatch::default()
            }),
        )
        .await?;
    assert_eq!(table.board_column_field_id(), None);
    let history = projects
        .activity(owner, id, PaginationOptions::default())
        .await?;
    assert_eq!(
        history.items.last().expect("view activity").changed_fields,
        ["views"]
    );
    let field = fields.get(owner, id, iteration).await?;
    fields
        .change(
            id,
            edit(field.record(), 5),
            FieldChange::Delete { task_count: 0 },
        )
        .await?;
    let parent = projects.get(owner, id).await?;
    projects
        .update(
            edit(parent.record(), 6),
            ProjectPatch {
                archived: Some(true),
                ..ProjectPatch::default()
            },
        )
        .await?;
    assert_eq!(
        views
            .change(id, edit(table.record(), 7), select(None))
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    Ok(())
}
