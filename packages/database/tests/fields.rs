mod common;

use crate::common::{TestResult, owners};
use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, FieldChange, FieldPatch, FieldService, FieldType, GoalService, NewField,
    PaginationOptions, ProjectFields, ProjectPatch, ProjectService, Record,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgFieldRepository, PgGoalRepository, PgProjectRepository, SqliteFieldRepository,
    SqliteGoalRepository, SqliteProjectRepository,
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
    let options = PaginationOptions {
        limit: 1,
        offset: 0,
    };
    let page = fields.list(owner, id, options).await?;
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0], number);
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
    assert_eq!(fields.list(owner, id, options).await?.items[0], date);
    assert_eq!(
        fields
            .change(id, edit(winner.record(), 4), patch(winner.order()))
            .await?,
        winner
    );
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 3);
    assert!(projects.delete(edit(current.record(), 2)).await.is_err());
    assert_eq!(fields.get(owner, id, date.id()).await?, date);
    fields
        .change(id, edit(date.record(), 4), FieldChange::Delete)
        .await?;
    assert!(fields.get(owner, id, date.id()).await.is_err());
    let current = projects.get(owner, id).await?;
    assert_eq!(current.record().revision(), 4);
    let archived = projects
        .update(
            edit(current.record(), 5),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(fields.get(owner, id, winner.id()).await?, winner);
    assert_eq!(
        fields
            .change(id, edit(winner.record(), 6), FieldChange::Delete)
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
        fields.list(owner, id, options).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    Ok(winner.id())
}

const TOMBSTONE: &str = "SELECT deleted_at FROM records WHERE id=$1 AND kind='project_field'";

#[tokio::test]
async fn sqlite_fields() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(SqliteProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
            pool.clone(),
        )))),
    );
    let fields = FieldService::new(Arc::new(SqliteFieldRepository::new(pool.clone())));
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
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let fields = FieldService::new(Arc::new(PgFieldRepository::new(pool.clone())));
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
