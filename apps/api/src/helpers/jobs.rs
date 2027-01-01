use std::sync::Arc;
use std::time::Duration;

use milestones_core::BoxError;
use milestones_core::domains::jobs::{Job, JobFailure};
use milestones_database::DbPool;
use milestones_database::repositories::{
    PgAuditRepository, PgJobRepository, PgMcpRepository, PgVaultCleanup,
};
use rsauth::{AuthError, AuthService, RsAuth};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::hosted::{Write, hosted_fault};
use crate::{AppState, LocalAttachments};

pub struct Runner(JoinHandle<()>);

struct Maintenance {
    audit: PgAuditRepository,
    mcp: PgMcpRepository,
    vault: PgVaultCleanup,
    storage: Option<Arc<LocalAttachments>>,
    app: Option<AppState>,
    audit_retention_days: u16,
}

impl Runner {
    pub fn start(
        db: DbPool,
        auth: &RsAuth,
        storage: Option<Arc<LocalAttachments>>,
        audit_retention_days: u16,
        shutdown: watch::Receiver<bool>,
    ) -> Self {
        Self::start_inner(db, auth, storage, None, audit_retention_days, shutdown)
    }

    pub(crate) fn start_hosted(app: AppState, shutdown: watch::Receiver<bool>) -> Self {
        Self::start_inner(
            app.db.clone(),
            &app.encryption.auth,
            app.attachments.clone(),
            Some(app.clone()),
            app.config.audit_retention_days,
            shutdown,
        )
    }

    fn start_inner(
        db: DbPool,
        auth: &RsAuth,
        storage: Option<Arc<LocalAttachments>>,
        app: Option<AppState>,
        audit_retention_days: u16,
        mut shutdown: watch::Receiver<bool>,
    ) -> Self {
        let sealer = crate::operator_sealer(auth);
        let maintenance = Maintenance {
            audit: PgAuditRepository::new(db.clone(), sealer.clone()),
            mcp: PgMcpRepository::new(db.clone(), sealer),
            vault: PgVaultCleanup(db.clone()),
            storage,
            app,
            audit_retention_days,
        };
        let jobs = PgJobRepository::new(db);
        let auth = auth.clone();
        Self(tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stopping| *stopping) => {}
                () = poll(jobs, auth, maintenance) => {}
            }
        }))
    }

    pub async fn stop(mut self) {
        // The HTTP server may also exit without a shutdown signal.
        self.0.abort();
        match timeout(Duration::from_secs(5), &mut self.0).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) if error.is_cancelled() => {}
            _ => tracing::warn!("api.jobs.stop.failed"),
        }
    }
}

async fn poll(jobs: PgJobRepository, auth: RsAuth, maintenance: Maintenance) {
    let maintenance = &maintenance;
    let (jobs, auth) = (&jobs, &auth);
    let worker = |job: Job| async move {
        loop {
            match timeout(Duration::from_secs(330), run(jobs, auth, maintenance, job)).await {
                Ok(Ok(())) => {}
                _ => tracing::warn!(job = job.name(), "api.jobs.poll.failed"),
            }
            sleep(Duration::from_secs(15)).await;
        }
    };
    tokio::join!(
        worker(Job::PurgeAuth),
        worker(Job::PurgeAudit),
        worker(Job::MaintainPlanning),
        worker(Job::RenewGroups),
        worker(Job::VaultCleanup),
    );
}

async fn run(
    jobs: &PgJobRepository,
    auth: &RsAuth,
    maintenance: &Maintenance,
    job: Job,
) -> Result<(), BoxError> {
    jobs.register(job).await?;
    let Some(claim) = jobs.claim(job).await? else {
        return Ok(());
    };
    let handler = async {
        match job {
            Job::MaintainPlanning => maintain_planning(maintenance).await.map_err(|error| {
                tracing::warn!(%error, "api.planning.maintain.failed");
                JobFailure::Handler
            }),
            Job::RenewGroups => {
                let renewal = auth
                    .renew_shared_groups()
                    .await
                    .map_err(|_| JobFailure::Handler)?;
                if renewal.saved != 0 {
                    tracing::info!(saved = renewal.saved, "api.sharing.renewed");
                }
                Ok(())
            }
            Job::VaultCleanup => clean_vaults(maintenance, auth.service())
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "api.vault.cleanup.failed");
                    JobFailure::Handler
                }),
            Job::PurgeAudit => tokio::try_join!(
                maintenance.audit.purge(maintenance.audit_retention_days),
                maintenance.mcp.purge(maintenance.audit_retention_days),
            )
            .map(|_| ())
            .map_err(|_| JobFailure::Handler),
            Job::PurgeAuth => auth
                .service()
                .purge()
                .await
                .map(|_| ())
                .map_err(|_| JobFailure::Handler),
        }
    };
    let result = timeout(Duration::from_secs(300), handler)
        .await
        .unwrap_or(Err(JobFailure::Timeout));
    if let Err(error) = result {
        tracing::warn!(
            job = job.name(),
            reason = error.code(),
            "api.jobs.handler.failed"
        );
    }
    if !claim.finish(result).await? {
        tracing::warn!(job = job.name(), "api.jobs.claim.stale");
    }
    Ok(())
}

async fn maintain_planning(maintenance: &Maintenance) -> Result<(), BoxError> {
    let Some(app) = &maintenance.app else {
        return Ok(());
    };
    for id in app.encryption.due_accounts().await? {
        if !app.encryption.server_can_open(id).await? {
            app.encryption.schedule_next(id, true).await?;
            continue;
        }
        let result = app
            .hosted
            .run(
                app.clone(),
                id,
                "milestones.planning.upkeep",
                Write::Maintenance,
                async move |engine| match engine.maintain().await {
                    Ok(()) => Ok(()),
                    Err(fault) => Err(hosted_fault(fault).await),
                },
            )
            .await;
        if result.is_err() {
            tracing::warn!(user_id = %id, "api.planning.account-upkeep.failed");
        }
        app.encryption.schedule_next(id, result.is_ok()).await?;
    }
    Ok(())
}

async fn clean_retired_groups(
    cleanup: &PgVaultCleanup,
    auth: &AuthService,
) -> Result<(), BoxError> {
    let mut after = None;
    loop {
        let ids = cleanup.groups(after).await?;
        let Some(last) = ids.last() else {
            return Ok(());
        };
        after = Some(*last);
        for id in ids {
            match auth.sharing().remove(&[id.into()]).await {
                Ok(_) => cleanup.forget_group(id).await?,
                // A descendant can be later in this scan. Try its parent again next run.
                Err(AuthError::SharingConflict) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

async fn clean_vaults(maintenance: &Maintenance, auth: &AuthService) -> Result<(), BoxError> {
    let cleanup = &maintenance.vault;
    clean_retired_groups(cleanup, auth).await?;
    let mut since = jiff_rsauth::Timestamp::from_microsecond(cleanup.observed_at().await?)?;
    let mut after = None;
    let vault = auth.vault();
    loop {
        let events = vault.started_over(since, after).await?;
        let Some(last) = events.last() else {
            break;
        };
        since = last.at;
        after = Some(last.user_id);
        if events.len() < rsauth::STARTED_OVER_PAGE as usize {
            break;
        }
    }
    if after.is_some() {
        if let Some(storage) = &maintenance.storage {
            storage.reconcile().await?;
        }
        cleanup.observe(since.as_microsecond()).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use milestones_database::operations::migrate;
    use rsauth::testing::Fakes;
    use rsauth::{AuthConfig, RsAuth};

    use super::*;

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
    async fn server_runs_purge_then_stops(pool: DbPool) -> Result<(), BoxError> {
        migrate::prepare(&pool, true).await?;
        let auth = RsAuth::builder()
            .ports(Fakes::new().ports())
            .config(
                AuthConfig::builder()
                    .encryption(
                        rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                            .expect("test encryption key"),
                    )
                    .public_url("https://app.example.com")
                    .opaque_setup(Fakes::SETUP)
                    .setup_token("test-only-setup-token")
                    .build()?,
            )
            .build()
            .await?;
        let jobs = PgJobRepository::new(pool.clone());
        let (stop, shutdown) = watch::channel(false);
        let mut runner = Runner::start(pool, &auth, None, 90, shutdown);
        let expected = [
            Job::PurgeAudit.name(),
            Job::PurgeAuth.name(),
            Job::MaintainPlanning.name(),
            Job::RenewGroups.name(),
            Job::VaultCleanup.name(),
        ];
        timeout(Duration::from_secs(5), async {
            loop {
                let rows = jobs.list().await.expect("schedules");
                if rows.len() >= expected.len()
                    && rows.iter().all(|row| row.last_finished_at.is_some())
                {
                    assert_eq!(
                        rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
                        expected
                    );
                    assert!(rows.iter().all(|row| row.last_error.is_none()));
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        stop.send_replace(true);
        timeout(Duration::from_secs(1), &mut runner.0).await??;
        assert!(jobs.claim(Job::PurgeAuth).await?.is_none());
        assert!(jobs.claim(Job::PurgeAudit).await?.is_none());
        Ok(())
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
    async fn the_cleanup_removes_a_goal_after_its_projects(pool: DbPool) -> Result<(), BoxError> {
        use uuid::Uuid;

        migrate::prepare(&pool, true).await?;
        let config = AuthConfig::builder()
            .encryption(rsauth::EncryptionConfig::new(Fakes::ENCRYPTION_KEY)?)
            .public_url("https://app.example.com")
            .opaque_setup(rsauth::opaque::generate_setup())
            .setup_token("test-only-setup-token")
            .build()?;
        let auth = RsAuth::builder()
            .pool(pool.clone())
            .config(config)
            .build()
            .await?;
        let parent = Uuid::from_u128(1);
        let child = Uuid::from_u128(2);
        // Only ancestry and the retirement queue matter to this maintenance operation.
        sqlx::query(
            "INSERT INTO auth.sharing_groups
             (created_at, updated_at, epoch, position, placed, id, parent_id, kid)
             VALUES (now(), now(), 1, 1, 1, $1, NULL, 'parent'),
                    (now(), now(), 1, 1, 1, $2, $1, 'child')",
        )
        .bind(parent)
        .bind(child)
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO retired_groups (id) VALUES ($1), ($2)")
            .bind(parent)
            .bind(child)
            .execute(&pool)
            .await?;

        let cleanup = PgVaultCleanup(pool.clone());
        clean_retired_groups(&cleanup, auth.service()).await?;
        assert_eq!(cleanup.groups(None).await?, [parent]);
        clean_retired_groups(&cleanup, auth.service()).await?;
        assert!(cleanup.groups(None).await?.is_empty());
        let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM auth.sharing_groups")
            .fetch_one(&pool)
            .await?;
        assert_eq!(remaining, 0);
        Ok(())
    }

    #[tokio::test]
    async fn stop_cancels_a_blocked_worker() {
        let (signal, closed) = tokio::sync::oneshot::channel::<()>();
        let runner = Runner(tokio::spawn(async move {
            let _signal = signal;
            std::future::pending::<()>().await;
        }));
        timeout(Duration::from_secs(1), runner.stop())
            .await
            .expect("bounded stop");
        assert!(closed.await.is_err());
    }
}
