use std::time::Duration;

use milestones_core::BoxError;
use milestones_core::domains::jobs::{Job, JobFailure};
use milestones_database::operations::migrate;
use milestones_database::repositories::{JobClaim, PgJobRepository};
use sqlx::PgPool;
use tokio::time::{sleep, timeout};

const JOB: Job = Job::PurgeAuth;

// A closed session can take a moment to disappear on PostgreSQL.
async fn reclaim(jobs: &PgJobRepository) -> Result<JobClaim, BoxError> {
    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(claim) = jobs.claim(JOB).await? {
                return Ok(claim);
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn retry_and_schedule_survive_restart(pool: PgPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let jobs = PgJobRepository::new(pool.clone());
    jobs.register(JOB).await?;
    for (count, delay) in [(1, 60), (2, 120)] {
        let claim = reclaim(&jobs).await?;
        assert!(claim.finish(Err(JobFailure::Handler)).await?);
        let restarted = PgJobRepository::new(pool.clone());
        restarted.register(JOB).await?;
        assert!(restarted.claim(JOB).await?.is_none());
        let row = &restarted.list().await?[0];
        assert_eq!(row.failures, count);
        assert_eq!(row.last_error.as_deref(), Some("handler_failed"));
        assert_eq!(spacing(&pool).await?, delay);
        sqlx::query("UPDATE scheduled_jobs SET next_run_at = now()")
            .execute(&pool)
            .await?;
    }
    assert!(reclaim(&jobs).await?.finish(Ok(())).await?);
    let row = &jobs.list().await?[0];
    assert_eq!(row.failures, 0);
    assert_eq!(row.last_error, None);
    assert_eq!(spacing(&pool).await?, 3600);
    assert!(jobs.claim(JOB).await?.is_none());
    Ok(())
}

async fn spacing(pool: &PgPool) -> sqlx::Result<i32> {
    sqlx::query_scalar(
        "SELECT extract(epoch FROM next_run_at - last_finished_at)::int FROM scheduled_jobs",
    )
    .fetch_one(pool)
    .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn concurrent_workers_cancel_and_fence(pool: PgPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let jobs = PgJobRepository::new(pool.clone());
    jobs.register(JOB).await?;
    let (a, b) = tokio::try_join!(jobs.claim(JOB), jobs.claim(JOB))?;
    assert_ne!(a.is_some(), b.is_some());
    let claim = a.or(b).expect("one winner");
    let worker = tokio::spawn(async move {
        let _claim = claim;
        std::future::pending::<()>().await;
    });
    assert!(jobs.claim(JOB).await?.is_none());
    worker.abort();
    assert!(worker.await.expect_err("cancelled").is_cancelled());
    let restarted = PgJobRepository::new(pool.clone());
    restarted.register(JOB).await?;
    let claim = reclaim(&restarted).await?;
    sqlx::query("UPDATE scheduled_jobs SET generation = generation + 1")
        .execute(&pool)
        .await?;
    assert!(!claim.finish(Ok(())).await?);
    assert!(reclaim(&jobs).await?.finish(Ok(())).await?);
    Ok(())
}
