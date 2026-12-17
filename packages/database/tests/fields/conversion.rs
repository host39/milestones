use crate::{at, edit, input};
use milestones_core::{
    DomainResult, Edit, FieldService, FieldType, FieldValue, PaginationOptions, ProjectField,
    ProjectFields, ProjectPatch, ProjectService, WorkFields, WorkParent, WorkScope, WorkService,
};
use uuid::Uuid;

pub async fn run(
    projects: &ProjectService,
    fields: &FieldService,
    work: &WorkService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<Uuid> {
    let (id, field, tasks) = prepare(projects, fields, work, owner).await?;
    let change = edit(field.record(), 10);
    let project_revision = projects.get(owner, id).await?.record().revision();
    let (snapshot, replacement) =
        assert_validation(fields, work, id, change, other, &tasks).await?;
    assert_rollback(
        projects,
        fields,
        change,
        &field,
        project_revision,
        &snapshot,
        (tasks[2], replacement),
    )
    .await?;
    let (converted, current) = assert_conversion(fields, id, change, snapshot, &tasks).await?;
    assert_tasks(fields, work, id, change, &tasks).await?;
    assert_project(
        projects,
        fields,
        id,
        owner,
        project_revision,
        &converted,
        current,
    )
    .await?;
    Ok(field.id())
}

async fn prepare(
    projects: &ProjectService,
    fields: &FieldService,
    work: &WorkService,
    owner: Uuid,
) -> DomainResult<(Uuid, ProjectField, Vec<Uuid>)> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Conversion".into(),
                ..Default::default()
            },
        )
        .await?;
    let id = project.id();
    let parent = WorkParent::Project(id);
    let field = fields
        .create(edit(project.record(), 1), input(FieldType::Text))
        .await?;
    let mut tasks = Vec::new();
    for text in ["Green", "Green", "green", "Retired", ""] {
        let current = projects.get(owner, id).await?;
        let task = work
            .create(
                parent,
                edit(current.record(), 2),
                None,
                WorkFields {
                    title: "Item".into(),
                    ..Default::default()
                },
            )
            .await?;
        tasks.push(task.id());
        if !text.is_empty() {
            fields
                .set_value(
                    id,
                    field.id(),
                    field.record().revision(),
                    edit(task.record(), 3),
                    Some(&FieldValue::Text(text.into())),
                )
                .await?;
        }
    }
    let deleted = work.get(owner, parent, tasks[3]).await?;
    work.delete(parent, edit(deleted.record(), 4)).await?;
    Ok((id, field, tasks))
}

async fn assert_validation(
    fields: &FieldService,
    work: &WorkService,
    id: Uuid,
    change: Edit,
    other: Uuid,
    tasks: &[Uuid],
) -> DomainResult<(Vec<(Uuid, i64)>, FieldValue)> {
    let owner = change.owner;
    let parent = WorkParent::Project(id);
    let preview = fields.impact(owner, id, change.id).await?;
    assert_eq!(preview.revision, change.expected_revision);
    assert_eq!(preview.task_count, 3);
    let inspected = preview.conversion_tasks.expect("text field");
    let mut expected = vec![(tasks[0], 2), (tasks[1], 2), (tasks[2], 2)];
    expected.sort_unstable();
    assert_eq!(inspected, expected);
    assert_eq!(
        fields
            .impact(other, id, change.id)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        fields
            .convert_text(
                id,
                Edit {
                    owner: other,
                    ..change
                },
                inspected.clone()
            )
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        fields
            .convert_text(id, change, inspected.clone())
            .await
            .unwrap_err()
            .code(),
        "VALIDATION_ERROR"
    );
    let third = work.get(owner, parent, tasks[2]).await?;
    let replacement = FieldValue::Text("Blue 🌊".into());
    fields
        .set_value(
            id,
            change.id,
            change.expected_revision,
            edit(third.record(), 5),
            Some(&replacement),
        )
        .await?;
    let snapshot = fields
        .impact(owner, id, change.id)
        .await?
        .conversion_tasks
        .expect("updated capture");
    assert_eq!(snapshot.len(), 3);
    assert!(snapshot.contains(&(tasks[2], 3)));
    for stale in [
        inspected,
        snapshot[1..].to_vec(),
        vec![(tasks[4], 1), (tasks[1], 2), (tasks[0], 2)],
    ] {
        assert_eq!(
            fields
                .convert_text(id, change, stale)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
    }
    Ok((snapshot, replacement))
}

async fn assert_rollback(
    projects: &ProjectService,
    fields: &FieldService,
    change: Edit,
    field: &ProjectField,
    project_revision: i64,
    snapshot: &[(Uuid, i64)],
    written: (Uuid, FieldValue),
) -> DomainResult<()> {
    let owner = change.owner;
    let id = field.project_id();
    let (task, replacement) = written;
    // Force the activity insert to fail after rewriting all child values and revisions.
    assert_eq!(
        fields
            .convert_text(
                id,
                Edit {
                    at: at(99),
                    ..change
                },
                snapshot.to_vec()
            )
            .await
            .unwrap_err()
            .code(),
        "INTERNAL_ERROR"
    );
    assert_eq!(fields.get(owner, id, field.id()).await?, *field);
    assert_eq!(
        projects.get(owner, id).await?.record().revision(),
        project_revision
    );
    assert_eq!(
        fields.value(owner, id, task, field.id()).await?,
        (3, Some(replacement))
    );
    Ok(())
}

async fn assert_conversion(
    fields: &FieldService,
    id: Uuid,
    change: Edit,
    snapshot: Vec<(Uuid, i64)>,
    tasks: &[Uuid],
) -> DomainResult<(ProjectField, Vec<(Uuid, i64)>)> {
    let converted = fields.convert_text(id, change, snapshot.clone()).await?;
    assert_eq!(converted.field_type(), FieldType::SingleSelect);
    assert_eq!(converted.record().revision(), 2);
    let preview = fields.impact(change.owner, id, change.id).await?;
    assert_eq!(preview.revision, 2);
    assert_eq!(preview.task_count, 3);
    assert_eq!(preview.conversion_tasks, None);
    assert_eq!(
        fields
            .convert_text(id, change, snapshot)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let current = vec![(tasks[0], 3), (tasks[1], 3), (tasks[2], 4)];
    assert_eq!(
        fields
            .convert_text(id, edit(converted.record(), 11), current.clone())
            .await?,
        converted
    );
    Ok((converted, current))
}

async fn assert_project(
    projects: &ProjectService,
    fields: &FieldService,
    id: Uuid,
    owner: Uuid,
    project_revision: i64,
    converted: &ProjectField,
    current: Vec<(Uuid, i64)>,
) -> DomainResult<()> {
    let project = projects.get(owner, id).await?;
    assert_eq!(project.record().revision(), project_revision + 1);
    let history = projects
        .activity(owner, id, PaginationOptions::default())
        .await?;
    let last = history.items.last().expect("project conversion");
    assert_eq!(last.changed_fields, ["fields"]);
    assert_eq!(last.occurred_at, at(10));
    projects
        .update(
            edit(project.record(), 12),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        fields
            .convert_text(id, edit(converted.record(), 13), current)
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    Ok(())
}

async fn assert_tasks(
    fields: &FieldService,
    work: &WorkService,
    project: Uuid,
    change: Edit,
    tasks: &[Uuid],
) -> DomainResult<()> {
    let owner = change.owner;
    let (revision, options) = fields.options(owner, project, change.id).await?;
    assert_eq!(revision, 2);
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].name, "Blue 🌊");
    assert_eq!(options[1].name, "Green");
    let parent = WorkParent::Project(project);
    for (index, choice, revision) in [(0, 1, 3), (1, 1, 3), (2, 0, 4)] {
        let item_id = tasks[index];
        assert_eq!(
            fields.value(owner, project, item_id, change.id).await?,
            (revision, Some(FieldValue::SingleSelect(options[choice].id)))
        );
        let history = work
            .activity(
                owner,
                WorkScope { parent, item_id },
                PaginationOptions::default(),
            )
            .await?;
        let last = history.items.last().expect("task conversion");
        assert_eq!(last.revision, revision);
        assert_eq!(last.occurred_at, at(10));
        assert_eq!(last.user_id, owner);
        assert_eq!(last.changed_fields, ["customFields"]);
    }
    let history = work
        .activity(
            owner,
            WorkScope {
                parent,
                item_id: tasks[3],
            },
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(history.total, 3);
    assert_eq!(
        history.items.last().expect("terminal event").changed_fields,
        ["deletedAt"]
    );
    assert_eq!(
        fields.value(owner, project, tasks[4], change.id).await?,
        (1, None)
    );
    Ok(())
}
