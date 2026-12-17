mod common;
#[path = "fields/conversion.rs"]
mod conversion;

use crate::common::{TestResult, owners};
use jiff::Timestamp;
use milestones_core::{
    ActivityAction, DomainResult, Edit, FieldChange, FieldPatch, FieldService, FieldType,
    FieldValue, GoalService, Iteration, IterationBatch, IterationSchedule, NewField, OptionInput,
    PaginationOptions, ProjectField, ProjectFields, ProjectHeader, ProjectPatch, ProjectService,
    Record, WorkFields, WorkParent, WorkScope, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgFieldRepository, PgGoalRepository, PgProjectRepository, PgWorkRepository,
    SqliteFieldRepository, SqliteGoalRepository, SqliteProjectRepository, SqliteWorkRepository,
};
use sqlx::{PgPool, sqlite::SqlitePoolOptions};
use std::sync::Arc;
use uuid::Uuid;

fn at(time: i64) -> Timestamp {
    Timestamp::from_microsecond(time).expect("fixture time")
}

fn edit(record: &Record, time: i64) -> Edit {
    Edit {
        owner: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(time),
    }
}

fn input(field_type: FieldType) -> NewField {
    NewField {
        title: format!("{field_type:?}"),
        field_type,
        unit: None,
        order: None,
    }
}

async fn lifecycle(
    projects: ProjectService,
    fields: FieldService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<Uuid> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Plans".into(),
                ..Default::default()
            },
        )
        .await?;
    let id = project.id();
    let (number, date) = create_fields(&projects, &fields, &project, other).await?;
    let winner = update_fields(&fields, owner, id, &number, &date).await?;
    let current = delete_field(&projects, &fields, owner, id, &date).await?;
    assert_project_activity(&projects, owner, id).await?;
    assert_archived_fields(&projects, &fields, &current, &winner).await?;
    Ok(winner.id())
}

const FIRST_FIELD: PaginationOptions = PaginationOptions {
    limit: 1,
    offset: 0,
};

async fn create_fields(
    projects: &ProjectService,
    fields: &FieldService,
    project: &ProjectHeader,
    other: Uuid,
) -> DomainResult<(ProjectField, ProjectField)> {
    let owner = project.record().owner();
    let id = project.id();
    // Reject history after the field and project writes. Both must roll back.
    let failed = fields
        .create(edit(project.record(), 99), input(FieldType::Text))
        .await
        .unwrap_err();
    assert_eq!(failed.code(), "INTERNAL_ERROR");
    assert_eq!(
        fields
            .list(owner, id, PaginationOptions::default())
            .await?
            .total,
        0
    );
    let first = edit(project.record(), 1);
    let number = fields
        .create(
            first,
            NewField {
                title: " Cost ".into(),
                unit: Some(" USD ".into()),
                ..input(FieldType::Number)
            },
        )
        .await?;
    assert_eq!(number.title(), "Cost");
    assert_eq!(number.unit(), Some("USD"));
    assert_eq!(
        fields
            .create(first, input(FieldType::Date))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    assert_eq!(
        fields.get(other, id, number.id()).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    let current = projects.get(owner, id).await?;
    let date = fields
        .create(edit(current.record(), 2), input(FieldType::Date))
        .await?;
    assert_eq!(date.order(), 1);
    let page = fields.list(owner, id, FIRST_FIELD).await?;
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0], number);
    Ok((number, date))
}

async fn update_fields(
    fields: &FieldService,
    owner: Uuid,
    id: Uuid,
    number: &ProjectField,
    date: &ProjectField,
) -> DomainResult<ProjectField> {
    let patch = |order| {
        FieldChange::Update(FieldPatch {
            order: Some(order),
            unit: Some(None),
            ..Default::default()
        })
    };
    assert!(
        fields
            .change(id, edit(date.record(), 3), patch(2))
            .await
            .is_err()
    );
    let change = edit(number.record(), 3);
    let (a, b) = tokio::join!(
        fields.change(id, change, patch(3)),
        fields.change(id, change, patch(4))
    );
    let (winner, loser) = match (a, b) {
        (Ok(field), Err(error)) | (Err(error), Ok(field)) => (field, error),
        _ => panic!("one writer must win"),
    };
    assert_eq!(loser.code(), "STALE_REVISION");
    assert_eq!(winner.unit(), None);
    assert_eq!(winner.record().revision(), 2);
    assert_eq!(fields.list(owner, id, FIRST_FIELD).await?.items[0], *date);
    assert_eq!(
        fields
            .change(id, edit(winner.record(), 4), patch(winner.order()))
            .await?,
        winner
    );
    Ok(winner)
}

async fn delete_field(
    projects: &ProjectService,
    fields: &FieldService,
    owner: Uuid,
    id: Uuid,
    date: &ProjectField,
) -> DomainResult<ProjectHeader> {
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 3);
    assert!(projects.delete(edit(current.record(), 2)).await.is_err());
    assert_eq!(fields.get(owner, id, date.id()).await?, *date);
    fields
        .change(
            id,
            edit(date.record(), 4),
            FieldChange::Delete { task_count: 0 },
        )
        .await?;
    assert!(fields.get(owner, id, date.id()).await.is_err());
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 4);
    Ok(current)
}

async fn assert_project_activity(
    projects: &ProjectService,
    owner: Uuid,
    id: Uuid,
) -> DomainResult<()> {
    let history = projects
        .activity(
            owner,
            id,
            PaginationOptions {
                offset: 1,
                limit: 10,
            },
        )
        .await?;
    assert_eq!(history.total, 4);
    assert_eq!(history.items.len(), 3);
    for (entry, (revision, time)) in history.items.iter().zip([(2, 1), (3, 2), (4, 4)]) {
        assert_eq!(entry.user_id, owner);
        assert_eq!(entry.action, ActivityAction::Updated);
        assert_eq!(entry.revision, revision);
        assert_eq!(entry.occurred_at, at(time));
        assert_eq!(entry.changed_fields, ["fields"]);
    }
    Ok(())
}

async fn assert_archived_fields(
    projects: &ProjectService,
    fields: &FieldService,
    current: &ProjectHeader,
    winner: &ProjectField,
) -> DomainResult<()> {
    let owner = current.record().owner();
    let id = current.id();
    let archived = projects
        .update(
            edit(current.record(), 5),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(fields.get(owner, id, winner.id()).await?, *winner);
    assert_eq!(
        fields
            .change(
                id,
                edit(winner.record(), 6),
                FieldChange::Delete { task_count: 0 }
            )
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    assert_eq!(
        fields
            .create(edit(archived.record(), 6), input(FieldType::Text))
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    projects.delete(edit(archived.record(), 7)).await?;
    assert_eq!(
        fields
            .list(owner, id, FIRST_FIELD)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(())
}

const RETAINED_OPTION: &str = "SELECT o.name FROM project_field_options o
    JOIN task_field_values v USING (owner_id, project_id, field_id)
    WHERE o.field_id=$1 AND o.sort_order IS NULL AND o.id=v.option_id";

const TOMBSTONE: &str = "SELECT deleted_at FROM records WHERE id=$1 AND kind='project_field'";

#[tokio::test]
async fn sqlite_fields() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    sqlx::query(
        "CREATE TRIGGER fail_history BEFORE INSERT ON record_activity
                 WHEN NEW.occurred_at = 99 BEGIN SELECT RAISE(ABORT, 'test rollback'); END",
    )
    .execute(&pool)
    .await?;
    sqlx::query(
        "CREATE TRIGGER fail_option BEFORE INSERT ON project_field_options
         WHEN NEW.name = 'Fail' BEGIN SELECT RAISE(ABORT, 'test rollback'); END",
    )
    .execute(&pool)
    .await?;
    sqlx::query("CREATE TRIGGER fail_iteration BEFORE INSERT ON project_field_iterations
         WHEN NEW.ordinal = 2 AND NEW.duration_days = 13 BEGIN SELECT RAISE(ABORT, 'test rollback'); END").execute(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
            pool.clone(),
        )))),
    );
    let fields = FieldService::new(Arc::new(SqliteFieldRepository::new(pool.clone())));
    let work = WorkService::new(Arc::new(SqliteWorkRepository::new(pool.clone())));
    values(
        &projects,
        &fields,
        &work,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .await?;
    select_fields(
        &projects,
        &fields,
        &work,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .await?;
    iterations(
        &projects,
        &fields,
        &work,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .await?;
    let converted = conversion::run(
        &projects,
        &fields,
        &work,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .await?;
    let error = sqlx::query("UPDATE project_fields SET field_type='text' WHERE id=$1")
        .bind(converted)
        .execute(&pool)
        .await
        .expect_err("typed assignments keep their field type");
    assert!(
        error
            .as_database_error()
            .is_some_and(|error| error.is_foreign_key_violation())
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(RETAINED_OPTION)
            .bind(converted)
            .fetch_one(&pool)
            .await?,
        "Retired"
    );
    let id = lifecycle(projects, fields, Uuid::from_u128(1), Uuid::from_u128(2)).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(TOMBSTONE)
            .bind(id)
            .fetch_one(&pool)
            .await?,
        7
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_fields(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    sqlx::query(
        "ALTER TABLE record_activity ADD CONSTRAINT fail_history CHECK (occurred_at <> 99)",
    )
    .execute(&pool)
    .await?;
    sqlx::query(
        "ALTER TABLE project_field_options ADD CONSTRAINT fail_option CHECK (name <> 'Fail')",
    )
    .execute(&pool)
    .await?;
    sqlx::query("ALTER TABLE project_field_iterations ADD CONSTRAINT fail_iteration CHECK (ordinal <> 2 OR duration_days <> 13)").execute(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let fields = FieldService::new(Arc::new(PgFieldRepository::new(pool.clone())));
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool.clone())));
    values(&projects, &fields, &work, owner, other).await?;
    select_fields(&projects, &fields, &work, owner, other).await?;
    iterations(&projects, &fields, &work, owner, other).await?;
    let converted = conversion::run(&projects, &fields, &work, owner, other).await?;
    let error = sqlx::query("UPDATE project_fields SET field_type='text' WHERE id=$1")
        .bind(converted)
        .execute(&pool)
        .await
        .expect_err("typed assignments keep their field type");
    assert!(
        error
            .as_database_error()
            .is_some_and(|error| error.is_foreign_key_violation())
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(RETAINED_OPTION)
            .bind(converted)
            .fetch_one(&pool)
            .await?,
        "Retired"
    );
    let id = lifecycle(projects, fields, owner, other).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(TOMBSTONE)
            .bind(id)
            .fetch_one(&pool)
            .await?,
        7
    );
    Ok(())
}

async fn values(
    projects: &ProjectService,
    fields: &FieldService,
    work: &WorkService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Plan".into(),
                ..Default::default()
            },
        )
        .await?;
    let id = project.id();
    let parent = WorkParent::Project(id);
    let task = work
        .create(
            parent,
            edit(project.record(), 1),
            None,
            WorkFields {
                title: "Grow".into(),
                ..Default::default()
            },
        )
        .await?;
    let leaf = work
        .create(
            WorkParent::Task {
                project_id: id,
                task_id: task.id(),
            },
            edit(task.record(), 2),
            None,
            WorkFields {
                title: "Dig".into(),
                ..Default::default()
            },
        )
        .await?;
    let task = work.get(owner, parent, task.id()).await?;
    let mut update = edit(task.record(), 4);
    assert_eq!(update.expected_revision, 2);
    for (kind, value) in [
        (FieldType::Text, FieldValue::Text(" \n  keep\t ".into())),
        (FieldType::Number, FieldValue::Number(-0.25)),
        (
            FieldType::Date,
            FieldValue::Date(jiff::civil::date(2028, 2, 29)),
        ),
    ] {
        let current = projects.get(owner, id).await?;
        let field = fields
            .create(edit(current.record(), 3), input(kind))
            .await?;
        let f = field.id();
        assert_eq!(
            fields.value(owner, id, update.id, f).await?,
            (update.expected_revision, None)
        );
        assert_value_scope(fields, id, leaf.id(), other, f, update, &value).await?;
        update = round_trip_value(fields, id, f, update, value, kind).await?;
    }
    update = retire_field(projects, fields, id, update).await?;
    let (text, update) = assert_value_rollback(projects, fields, id, update).await?;
    assert_task_activity(
        work,
        owner,
        WorkScope {
            parent,
            item_id: task.id(),
        },
    )
    .await?;
    assert_archived_values(projects, fields, work, id, text, update).await
}

async fn assert_value_scope(
    fields: &FieldService,
    id: Uuid,
    leaf: Uuid,
    other: Uuid,
    field: Uuid,
    update: Edit,
    value: &FieldValue,
) -> DomainResult<()> {
    let owner = update.owner;
    for (user, project_id, task_id) in [
        (other, id, update.id),
        (owner, id, leaf),
        (owner, Uuid::now_v7(), update.id),
    ] {
        assert_eq!(
            fields
                .value(user, project_id, task_id, field)
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
        let wrong = Edit {
            owner: user,
            id: task_id,
            ..update
        };
        assert_eq!(
            fields
                .set_value(project_id, field, 1, wrong, Some(value))
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
    }
    Ok(())
}

async fn round_trip_value(
    fields: &FieldService,
    id: Uuid,
    f: Uuid,
    mut update: Edit,
    value: FieldValue,
    kind: FieldType,
) -> DomainResult<Edit> {
    let owner = update.owner;
    let invalid = if kind == FieldType::Number {
        FieldValue::Text("3".into())
    } else {
        FieldValue::Number(3.0)
    };
    assert!(
        fields
            .set_value(id, f, 1, update, Some(&invalid))
            .await
            .is_err()
    );
    let revision = fields.set_value(id, f, 1, update, Some(&value)).await?;
    assert_eq!(revision, update.expected_revision + 1);
    assert_eq!(
        fields
            .set_value(id, f, 1, update, Some(&value))
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    update.expected_revision = revision;
    assert_eq!(
        fields.set_value(id, f, 1, update, Some(&value)).await?,
        revision
    );
    assert_eq!(
        fields.value(owner, id, update.id, f).await?,
        (revision, Some(value))
    );
    assert_eq!(
        fields.set_value(id, f, 1, update, None).await?,
        revision + 1
    );
    update.expected_revision += 1;
    assert_eq!(
        fields.set_value(id, f, 1, update, None).await?,
        revision + 1
    );
    assert_eq!(
        fields.value(owner, id, update.id, f).await?,
        (revision + 1, None)
    );
    Ok(update)
}

async fn retire_field(
    projects: &ProjectService,
    fields: &FieldService,
    id: Uuid,
    mut update: Edit,
) -> DomainResult<Edit> {
    let owner = update.owner;
    let current = projects.get(owner, id).await?;
    let retired = fields
        .create(edit(current.record(), 4), input(FieldType::Number))
        .await?;
    let preview = fields.impact(owner, id, retired.id()).await?;
    assert_eq!(preview.task_count, 0);
    update.expected_revision = fields
        .set_value(id, retired.id(), 1, update, Some(&FieldValue::Number(0.0)))
        .await?;
    let stale = fields
        .change(
            id,
            edit(retired.record(), 4),
            FieldChange::Delete {
                task_count: preview.task_count,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(stale.code(), "STALE_REVISION");
    assert_eq!(fields.get(owner, id, retired.id()).await?, retired);
    assert_eq!(
        fields.value(owner, id, update.id, retired.id()).await?,
        (update.expected_revision, Some(FieldValue::Number(0.0)))
    );
    fields
        .change(
            id,
            edit(retired.record(), 4),
            FieldChange::Delete { task_count: 1 },
        )
        .await?;
    assert_eq!(
        fields
            .value(owner, id, update.id, retired.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        fields
            .set_value(id, retired.id(), 1, update, None)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(update)
}

async fn assert_value_rollback(
    projects: &ProjectService,
    fields: &FieldService,
    id: Uuid,
    mut update: Edit,
) -> DomainResult<(Uuid, Edit)> {
    let owner = update.owner;
    let project = projects.get(owner, id).await?;
    let text = fields
        .create(edit(project.record(), 4), input(FieldType::Text))
        .await?;
    let empty = FieldValue::Text(String::new());
    update.expected_revision = fields
        .set_value(id, text.id(), 1, update, Some(&empty))
        .await?;
    assert_eq!(
        fields.value(owner, id, update.id, text.id()).await?.1,
        Some(empty)
    );
    let failed = fields
        .set_value(
            id,
            text.id(),
            1,
            Edit {
                at: at(99),
                ..update
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(failed.code(), "INTERNAL_ERROR");
    assert_eq!(
        fields.value(owner, id, update.id, text.id()).await?,
        (
            update.expected_revision,
            Some(FieldValue::Text(String::new()))
        )
    );
    Ok((text.id(), update))
}

async fn assert_task_activity(
    work: &WorkService,
    owner: Uuid,
    scope: WorkScope,
) -> DomainResult<()> {
    let history = work
        .activity(
            owner,
            scope,
            PaginationOptions {
                offset: 2,
                limit: 20,
            },
        )
        .await?;
    assert_eq!(history.total, 10);
    assert_eq!(history.items.len(), 8);
    for (revision, entry) in (3..=10).zip(&history.items) {
        assert_eq!(entry.user_id, owner);
        assert_eq!(entry.action, ActivityAction::Updated);
        assert_eq!(entry.revision, revision);
        assert_eq!(entry.occurred_at, at(4));
        assert_eq!(entry.changed_fields, ["customFields"]);
    }
    Ok(())
}

async fn assert_archived_values(
    projects: &ProjectService,
    fields: &FieldService,
    work: &WorkService,
    id: Uuid,
    text: Uuid,
    update: Edit,
) -> DomainResult<()> {
    let owner = update.owner;
    let parent = WorkParent::Project(id);
    let current = projects.get(owner, id).await?;
    projects
        .update(
            edit(current.record(), 5),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        fields
            .set_value(id, text, 1, update, None)
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    assert!(fields.value(owner, id, update.id, text).await?.1.is_some());
    assert_eq!(
        work.get(owner, parent, update.id)
            .await?
            .record()
            .revision(),
        update.expected_revision
    );
    Ok(())
}

fn choice(id: Option<Uuid>, name: &str) -> OptionInput {
    OptionInput {
        id,
        name: name.to_owned(),
        color: [245, 112, 1],
        description: "Team".into(),
    }
}

async fn select_fields(
    projects: &ProjectService,
    fields: &FieldService,
    work: &WorkService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Select".into(),
                ..Default::default()
            },
        )
        .await?;
    let id = project.id();
    let parent = WorkParent::Project(id);
    let task = work
        .create(
            parent,
            edit(project.record(), 1),
            None,
            WorkFields {
                title: "Task".into(),
                ..Default::default()
            },
        )
        .await?;
    let current = projects.get(owner, id).await?;
    let field = fields
        .create(edit(current.record(), 2), input(FieldType::SingleSelect))
        .await?;
    let current = projects.get(owner, id).await?;
    let second = fields
        .create(edit(current.record(), 2), input(FieldType::SingleSelect))
        .await?;
    let (edit_options, a, b) = prepare_options(fields, id, &field, other).await?;
    let set = edit(task.record(), 4);
    select_and_reorder(fields, id, &second, edit_options, set, a, b).await?;
    remove_options(fields, work, id, edit_options, set, a, b).await?;
    let current = projects.get(owner, id).await?;
    projects
        .update(
            edit(current.record(), 10),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    let add = Edit {
        expected_revision: 5,
        ..edit(field.record(), 11)
    };
    assert_eq!(
        fields
            .replace_options(id, add, vec![choice(None, "A")])
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    assert_eq!(fields.options(owner, id, field.id()).await?, (5, vec![]));
    Ok(())
}

async fn prepare_options(
    fields: &FieldService,
    id: Uuid,
    field: &ProjectField,
    other: Uuid,
) -> DomainResult<(Edit, Uuid, Uuid)> {
    let owner = field.record().owner();
    let first = edit(field.record(), 3);
    assert_eq!(fields.options(owner, id, field.id()).await?, (1, vec![]));
    assert_eq!(
        fields
            .options(other, id, field.id())
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    let (revision, options) = fields
        .replace_options(id, first, vec![choice(None, " A "), choice(None, "B")])
        .await?;
    assert_eq!(revision, 2);
    let a = options[0].id;
    let b = options[1].id;
    assert_eq!(options[0].name, "A");
    assert_eq!(
        fields.options(owner, id, field.id()).await?,
        (revision, options)
    );
    assert_eq!(
        fields
            .replace_options(id, first, vec![])
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let edit_options = Edit {
        expected_revision: revision,
        ..first
    };
    let unchanged = fields
        .replace_options(
            id,
            edit_options,
            vec![choice(Some(a), "A"), choice(Some(b), "B")],
        )
        .await?;
    assert_eq!(unchanged.0, revision);
    // The revision update and retirement of existing positions precede this failing insert.
    let error = fields
        .replace_options(id, edit_options, vec![choice(None, "Fail")])
        .await
        .unwrap_err();
    assert_eq!(error.code(), "INTERNAL_ERROR");
    assert_eq!(fields.options(owner, id, field.id()).await?, unchanged);
    Ok((edit_options, a, b))
}

async fn select_and_reorder(
    fields: &FieldService,
    id: Uuid,
    second: &ProjectField,
    edit_options: Edit,
    set: Edit,
    a: Uuid,
    b: Uuid,
) -> DomainResult<()> {
    let selected = FieldValue::SingleSelect(a);

    assert_eq!(
        fields
            .set_value(id, second.id(), 1, set, Some(&selected))
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        fields
            .replace_options(id, edit(second.record(), 4), vec![choice(Some(a), "A")])
            .await
            .unwrap_err()
            .code(),
        "VALIDATION_ERROR"
    );
    assert_eq!(
        fields
            .set_value(
                id,
                edit_options.id,
                edit_options.expected_revision,
                set,
                Some(&selected)
            )
            .await?,
        2
    );
    assert_eq!(
        fields
            .replace_options(id, edit_options, vec![])
            .await
            .unwrap_err()
            .code(),
        "OPTION_IN_USE"
    );
    let (changed, reordered) = fields
        .replace_options(
            id,
            edit_options,
            vec![choice(Some(b), "B"), choice(Some(a), "Renamed")],
        )
        .await?;
    assert_eq!(changed, 3);
    assert_eq!(reordered[1].id, a);
    assert_eq!(
        fields.options(set.owner, id, edit_options.id).await?,
        (changed, reordered)
    );
    assert_eq!(
        fields.value(set.owner, id, set.id, edit_options.id).await?,
        (2, Some(selected))
    );
    Ok(())
}

async fn remove_options(
    fields: &FieldService,
    work: &WorkService,
    id: Uuid,
    first: Edit,
    set: Edit,
    a: Uuid,
    b: Uuid,
) -> DomainResult<()> {
    let selected = FieldValue::SingleSelect(a);
    let clear = Edit {
        expected_revision: 2,
        at: at(5),
        ..set
    };
    // The selected ID survived a rename. The task revision is still current.
    for value in [Some(&selected), Some(&FieldValue::SingleSelect(b)), None] {
        assert_eq!(
            fields
                .set_value(id, first.id, first.expected_revision, clear, value)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
    }
    assert_eq!(
        fields.value(clear.owner, id, clear.id, first.id).await?,
        (2, Some(FieldValue::SingleSelect(a)))
    );
    assert_eq!(fields.set_value(id, first.id, 3, clear, None).await?, 3);
    let revision = fields
        .replace_options(
            id,
            Edit {
                expected_revision: 3,
                at: at(6),
                ..first
            },
            vec![choice(Some(b), "B")],
        )
        .await?
        .0;
    assert_eq!(revision, 4);
    let update = Edit {
        expected_revision: 3,
        at: at(7),
        ..set
    };
    assert_eq!(
        fields
            .set_value(id, first.id, revision, update, Some(&selected))
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    fields
        .set_value(
            id,
            first.id,
            revision,
            update,
            Some(&FieldValue::SingleSelect(b)),
        )
        .await?;
    work.delete(
        WorkParent::Project(id),
        Edit {
            expected_revision: 4,
            at: at(8),
            ..set
        },
    )
    .await?;
    let remove = Edit {
        expected_revision: 4,
        at: at(9),
        ..first
    };
    assert_eq!(
        fields.replace_options(id, remove, vec![]).await?,
        (5, vec![])
    );
    assert_eq!(fields.options(set.owner, id, first.id).await?, (5, vec![]));
    Ok(())
}

fn schedule() -> IterationBatch {
    IterationBatch {
        first_date: jiff::civil::date(2028, 2, 28),
        duration_days: 2,
        count: 2,
        break_days: 1,
    }
}

async fn iterations(
    projects: &ProjectService,
    fields: &FieldService,
    work: &WorkService,
    owner: Uuid,
    other: Uuid,
) -> DomainResult<()> {
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Calendar".into(),
                ..Default::default()
            },
        )
        .await?;
    let id = project.id();
    let task = work
        .create(
            WorkParent::Project(id),
            edit(project.record(), 1),
            None,
            WorkFields {
                title: "Plan".into(),
                ..Default::default()
            },
        )
        .await?;
    let current = projects.get(owner, id).await?;
    let field = fields
        .create(edit(current.record(), 2), input(FieldType::Iteration))
        .await?;
    let current = projects.get(owner, id).await?;
    let second = fields
        .create(edit(current.record(), 2), input(FieldType::Iteration))
        .await?;
    let initial = edit(field.record(), 3);
    let items = start_calendar(fields, id, initial, other).await?;
    assert_iteration_assignment(
        projects,
        fields,
        id,
        edit(task.record(), 4),
        second.id(),
        initial,
        &items,
    )
    .await?;
    schedule_changes(fields, id, initial).await?;
    assert_archived_calendar(projects, fields, id, initial, items[0].id).await
}

async fn start_calendar(
    fields: &FieldService,
    id: Uuid,
    initial: Edit,
    other: Uuid,
) -> DomainResult<Vec<Iteration>> {
    let owner = initial.owner;
    let field = initial.id;
    let page = PaginationOptions::default();
    assert_eq!(
        fields
            .iterations(other, id, field, page)
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        fields.options(owner, id, field).await.unwrap_err().code(),
        "VALIDATION_ERROR"
    );
    // The second inserted cycle fails. No earlier cycle or revision may survive.
    let fail = IterationBatch {
        duration_days: 13,
        ..schedule()
    };
    assert_eq!(
        fields
            .append_iterations(id, initial, fail)
            .await
            .unwrap_err()
            .code(),
        "INTERNAL_ERROR"
    );
    let (revision, empty) = fields.iterations(owner, id, field, page).await?;
    assert_eq!((revision, empty.total), (1, 0));
    let (revision, items) = fields.append_iterations(id, initial, schedule()).await?;
    assert_eq!(revision, 2);
    Ok(items)
}

async fn assert_iteration_assignment(
    projects: &ProjectService,
    fields: &FieldService,
    id: Uuid,
    set: Edit,
    second: Uuid,
    initial: Edit,
    items: &[Iteration],
) -> DomainResult<()> {
    let owner = initial.owner;
    let field = initial.id;
    let selected = FieldValue::Iteration(items[0].id);
    assert_eq!(
        fields
            .set_value(id, second, 1, set, Some(&selected))
            .await
            .unwrap_err()
            .code(),
        "ENTITY_NOT_FOUND"
    );
    assert_eq!(
        fields.set_value(id, field, 2, set, Some(&selected)).await?,
        2
    );
    extend_calendar(fields, id, initial, items).await?;
    assert_iteration_edits(projects, fields, id, initial, items).await?;
    assert_eq!(
        fields.value(owner, id, set.id, field).await?,
        (2, Some(selected))
    );
    assert_eq!(
        fields
            .set_value(
                id,
                field,
                5,
                Edit {
                    expected_revision: 2,
                    at: at(6),
                    ..set
                },
                None
            )
            .await?,
        3
    );
    Ok(())
}

async fn assert_archived_calendar(
    projects: &ProjectService,
    fields: &FieldService,
    id: Uuid,
    initial: Edit,
    cycle: Uuid,
) -> DomainResult<()> {
    let owner = initial.owner;
    let current = projects.get(owner, id).await?;
    projects
        .update(
            edit(current.record(), 7),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        fields
            .update_iteration(id, initial, cycle, None, 3)
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    let next = Edit {
        expected_revision: 3,
        at: at(8),
        ..initial
    };
    assert_eq!(
        fields
            .append_iterations(id, next, schedule())
            .await
            .unwrap_err()
            .code(),
        "PROJECT_ARCHIVED"
    );
    assert_eq!(
        fields
            .iterations(owner, id, initial.id, PaginationOptions::default())
            .await?
            .1
            .total,
        4
    );
    Ok(())
}

async fn extend_calendar(
    fields: &FieldService,
    id: Uuid,
    initial: Edit,
    items: &[Iteration],
) -> DomainResult<()> {
    assert_eq!(
        fields
            .append_iterations(id, initial, schedule())
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let update = Edit {
        expected_revision: 2,
        at: at(5),
        ..initial
    };
    assert_eq!(
        fields
            .append_iterations(id, update, schedule())
            .await
            .unwrap_err()
            .code(),
        "ITERATION_OVERLAP"
    );
    let next = IterationBatch {
        first_date: jiff::civil::date(2028, 3, 10),
        duration_days: 7,
        count: 1,
        break_days: 0,
    };
    let (revision, appended) = fields.append_iterations(id, update, next).await?;
    assert_eq!(revision, 3);
    assert_eq!(appended[0].ordinal, 3);
    let (version, history) = fields
        .iterations(
            initial.owner,
            id,
            initial.id,
            PaginationOptions {
                limit: 2,
                offset: 0,
            },
        )
        .await?;
    assert_eq!((version, history.total), (3, 3));
    assert_eq!(history.items, items);
    let (_, tail) = fields
        .iterations(
            initial.owner,
            id,
            initial.id,
            PaginationOptions {
                limit: 1,
                offset: 2,
            },
        )
        .await?;
    assert_eq!(tail.items, appended);
    Ok(())
}

async fn rejected_edits(
    fields: &FieldService,
    project: Uuid,
    change: Edit,
    items: &[Iteration],
) -> DomainResult<Vec<Iteration>> {
    let original = &items[0];
    let fail = Edit {
        at: at(99),
        ..change
    };
    assert_eq!(
        fields
            .update_iteration(project, fail, original.id, Some("Rollback"), 3)
            .await
            .unwrap_err()
            .code(),
        "INTERNAL_ERROR"
    );
    let (revision, unchanged) = fields
        .iterations(
            change.owner,
            project,
            change.id,
            PaginationOptions::default(),
        )
        .await?;
    assert_eq!(revision, 3);
    assert_eq!(&unchanged.items[..2], items);
    assert_eq!(
        fields
            .update_iteration(project, change, original.id, Some("Overlap"), 4)
            .await
            .unwrap_err()
            .code(),
        "ITERATION_OVERLAP"
    );
    Ok(unchanged.items)
}

async fn assert_iteration_edits(
    projects: &ProjectService,
    fields: &FieldService,
    project: Uuid,
    field: Edit,
    items: &[Iteration],
) -> DomainResult<()> {
    let original = &items[0];
    let before = projects.get(field.owner, project).await?;
    let change = Edit {
        expected_revision: 3,
        at: at(6),
        ..field
    };
    let unchanged = rejected_edits(fields, project, change, items).await?;
    let (revision, named) = fields
        .update_iteration(project, change, original.id, Some("  Launch  "), 3)
        .await?;
    let expected = Iteration {
        name: Some("Launch".into()),
        duration_days: 3,
        last_date: jiff::civil::date(2028, 3, 1),
        ..original.clone()
    };
    assert_eq!((revision, &named), (4, &expected));
    assert_eq!(
        fields
            .update_iteration(project, change, original.id, Some("Launch"), 3)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let current = Edit {
        expected_revision: 4,
        ..change
    };
    assert_eq!(
        fields
            .update_iteration(project, current, original.id, Some("Launch"), 3)
            .await?,
        (4, named)
    );
    let (revision, calendar) = fields
        .iterations(field.owner, project, field.id, PaginationOptions::default())
        .await?;
    assert_eq!(revision, 4);
    assert_eq!(calendar.items[0], expected);
    assert_eq!(calendar.items[1..], unchanged[1..]);
    let after = projects.get(field.owner, project).await?;
    assert_eq!(after.record().revision(), before.record().revision() + 1);
    let history = projects
        .activity(field.owner, project, PaginationOptions::default())
        .await?;
    let last = history.items.last().expect("iteration history");
    assert_eq!(last.revision, after.record().revision());
    assert_eq!(last.changed_fields, ["fields"]);
    assert_eq!(
        fields
            .update_iteration(project, current, original.id, None, original.duration_days)
            .await?,
        (5, original.clone())
    );
    Ok(())
}

async fn schedule_changes(fields: &FieldService, project: Uuid, initial: Edit) -> DomainResult<()> {
    let edit = Edit {
        expected_revision: 5,
        at: at(7),
        ..initial
    };
    let cadence = IterationSchedule::new(14, 2)?;
    let next = Some(cadence);
    assert_eq!(
        fields
            .iteration_schedule(edit.owner, project, edit.id)
            .await?,
        (5, None)
    );
    assert_eq!(fields.set_iteration_schedule(project, edit, next).await?, 6);
    assert_eq!(
        fields
            .iteration_schedule(edit.owner, project, edit.id)
            .await?,
        (6, next)
    );
    let current = Edit {
        expected_revision: 6,
        ..edit
    };
    assert_eq!(
        fields
            .set_iteration_schedule(project, current, next)
            .await?,
        6
    );
    scheduled_resize(fields, project, current, cadence).await?;
    let clear = Edit {
        expected_revision: 8,
        ..edit
    };
    assert_eq!(
        fields.set_iteration_schedule(project, clear, None).await?,
        9
    );
    assert_eq!(
        fields
            .iteration_schedule(edit.owner, project, edit.id)
            .await?,
        (9, None)
    );
    Ok(())
}

async fn scheduled_resize(
    fields: &FieldService,
    project: Uuid,
    edit: Edit,
    cadence: IterationSchedule,
) -> DomainResult<()> {
    let (_, calendar) = fields
        .iterations(edit.owner, project, edit.id, PaginationOptions::default())
        .await?;
    let tail = calendar.items.last().expect("saved cycle");
    let upcoming = |end| cadence.upcoming(end, tail.first_date).expect("next batch");
    let pending = upcoming(tail.last_date);
    let (revision, resized) = fields
        .update_iteration(project, edit, tail.id, None, 8)
        .await?;
    assert_eq!(
        (revision, resized.last_date),
        (7, jiff::civil::date(2028, 3, 17))
    );
    assert_eq!(
        fields
            .iteration_schedule(edit.owner, project, edit.id)
            .await?,
        (7, Some(cadence))
    );
    assert_eq!(
        fields
            .append_iterations(project, edit, pending)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    let current = Edit {
        expected_revision: revision,
        ..edit
    };
    let (revision, added) = fields
        .append_iterations(project, current, upcoming(resized.last_date))
        .await?;
    assert_eq!(
        (revision, added[0].first_date),
        (8, jiff::civil::date(2028, 3, 20))
    );
    assert_eq!(
        fields
            .update_iteration(project, current, tail.id, None, 11)
            .await
            .unwrap_err()
            .code(),
        "STALE_REVISION"
    );
    Ok(())
}
