use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    GoalService, PaginationOptions, ProjectFields, ProjectService, ViewFilter, ViewLayout,
    ViewRepository,
};
use milestones_database::repositories::{PgGoalRepository, PgProjectRepository, PgViewRepository};
use sqlx::{PgPool, query};
use uuid::Uuid;

use crate::common::{TestResult, owners};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn iteration_progress_uses_defined_cycles_and_the_full_saved_filter(
    pool: PgPool,
) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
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
    let views = PgViewRepository::new(pool.clone());
    let saved = views
        .list(owner, project_id, PaginationOptions::default())
        .await?
        .items
        .into_iter()
        .find(|view| view.layout() == ViewLayout::Table)
        .expect("Table");
    let view = saved.id();
    query("UPDATE project_views SET task_filter = 'priority:high' WHERE id = $1")
        .bind(view)
        .execute(&pool)
        .await?;
    let field = Uuid::now_v7();
    query("INSERT INTO records (owner_id,id,kind,created_at,updated_at) VALUES ($1,$2,'project_field',1,1)")
        .bind(owner).bind(field).execute(&pool).await?;
    query("INSERT INTO project_fields (owner_id,project_id,id,sort_order,title,field_type) VALUES ($1,$2,$3,0,'Cycle','iteration')")
        .bind(owner).bind(project_id).bind(field).execute(&pool).await?;
    let current = Uuid::now_v7();
    let empty = Uuid::now_v7();
    query("INSERT INTO project_field_iterations (owner_id,project_id,field_id,id,ordinal,duration_days,first_date,last_date,previous_end)
           VALUES ($1,$2,$3,$4,1,7,DATE '2026-03-01',DATE '2026-03-07',NULL),
           ($1,$2,$3,$5,2,7,DATE '2026-03-09',DATE '2026-03-15',DATE '2026-03-07')")
        .bind(owner).bind(project_id).bind(field).bind(current).bind(empty).execute(&pool).await?;
    for (status, priority, deleted) in [
        ("done", "high", false),
        ("todo", "high", false),
        ("done", "low", false),
        ("done", "high", true),
    ] {
        let task = Uuid::now_v7();
        query("INSERT INTO records (owner_id,id,kind,created_at,updated_at,deleted_at) VALUES ($1,$2,'task',1,1,$3)")
            .bind(owner).bind(task).bind(deleted.then_some(1_i64)).execute(&pool).await?;
        query("INSERT INTO work_items (owner_id,project_id,id,kind,title,title_key,status,priority) VALUES ($1,$2,$3,'task','Work','work',$4,$5)")
            .bind(owner).bind(project_id).bind(task).bind(status).bind(priority).execute(&pool).await?;
        query("INSERT INTO task_field_values (owner_id,project_id,task_id,field_id,field_type,iteration_id) VALUES ($1,$2,$3,$4,'iteration',$5)")
            .bind(owner).bind(project_id).bind(task).bind(field).bind(current).execute(&pool).await?;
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
