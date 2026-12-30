//! Composition root for the HTTP server.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use milestones_core::BoxError;
use milestones_database::operations::migrate;
use milestones_database::{DbPool, Env, EnvParser};
use milestones_logger::LoggerOptions;
use rsauth::{AuthConfig, RsAuth};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::helpers::jobs::Runner;
use crate::helpers::serve::Limits;
use crate::{AppDependencies, AppState, LocalAttachments, assemble_app};

pub struct ApiContext {
    pub stream_shutdown: watch::Sender<bool>,
    pub config: AppConfig,
    pub app: Router,
    pub db: DbPool,
    pub oidc_issuer: Option<String>,
    auth: RsAuth,
    state: AppState,
    attachments: Option<Arc<LocalAttachments>>,
}

impl ApiContext {
    /// Prepare the schemas before building services or accepting requests.
    pub async fn create() -> Result<Self, BoxError> {
        let env = Env::load();
        let config = AppConfig::parse(&env)?;
        let auth_config = auth_config(&env)?;
        if auth_config.forward().is_some() && config.web_origin.is_none() {
            return Err("api.auth.forward.requires_web_origin".into());
        }
        // Browsers bind each sign-in to the origin they are on.
        if let Some(origin) = &config.web_origin
            && origin.as_str() != auth_config.public_url()
        {
            return Err("api.auth.public_url.differs_from_web_origin".into());
        }
        if let Some(recovery) = auth_config.email().and_then(|email| email.recovery_url())
            && !config
                .web_origin
                .as_ref()
                .is_some_and(|origin| recovery == format!("{}/auth/recover", origin.as_str()))
        {
            return Err("api.auth.recovery.requires_same_origin_landing".into());
        }
        let oidc_issuer = auth_config.oidc().map(|config| config.issuer().to_owned());
        milestones_logger::init(LoggerOptions {
            environment: config.environment,
            level: config.log_level,
        })?;

        let db = milestones_database::create_pool(&config.db);
        migrate::prepare(&db, config.auto_migrate).await?;
        let builder = RsAuth::builder().pool(db.clone()).config(auth_config);
        #[cfg(feature = "mail")]
        let builder = if let Some(smtp) = rsauth::smtp::SmtpConfig::parse(env.vars())? {
            builder.mailer(Arc::new(rsauth::smtp::SmtpMailer::start(&smtp).await?))
        } else {
            builder
        };
        let auth = builder.build().await?;
        let stream_shutdown = watch::Sender::new(false);
        let attachments = match &config.attachment_storage_root {
            None => None,
            Some(path) => {
                let storage = LocalAttachments::open(path, db.clone()).await?;
                storage.reconcile().await?;
                Some(Arc::new(storage))
            }
        };
        let (app, state) = assemble_app(AppDependencies {
            stream_shutdown: stream_shutdown.clone(),
            attachments: attachments.clone(),
            config: config.clone(),
            db: db.clone(),
            auth: auth.clone(),
        });

        Ok(Self {
            stream_shutdown,
            attachments,
            config,
            app,
            state,
            db,
            auth,
            oidc_issuer,
        })
    }

    pub fn connection_limits(&self) -> Limits {
        Limits {
            trusted_proxies: self.auth.config().trusted_proxies().into(),
            ..Limits::default()
        }
    }

    pub fn start_jobs(&self) -> Runner {
        Runner::start_hosted(
            self.state.clone(),
            &self.auth,
            self.stream_shutdown.subscribe(),
        )
    }

    pub fn collect_attachments(&self) -> Option<JoinHandle<()>> {
        let storage = self.attachments.clone()?;
        Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(300)).await;
                if storage.reconcile().await.is_err() {
                    tracing::warn!("api.attachments.reconcile.failed");
                }
            }
        }))
    }

    /// Releases resources. Call once the server has stopped accepting requests.
    pub async fn close(self) {
        self.auth.drain(Duration::from_secs(10)).await;
        self.db.close().await;
    }
}

/// Reseal server-readable fields after configuring the new key on every instance.
pub async fn reseal() -> Result<(), BoxError> {
    use milestones_database::config::{connect_options, pool_options};
    use milestones_database::repositories::{
        AUDIT_PEER_FIELD, INVITATION_HANDLE_FIELD, MCP_UNDO_FIELD,
    };
    use rsauth::SealedColumn;

    let env = Env::load();
    let config = AppConfig::parse(&env)?;
    let auth = auth_config(&env)?;
    let encryption = auth.encryption().ok_or("api.auth.encryption-key.missing")?;
    milestones_logger::init(LoggerOptions {
        environment: config.environment,
        level: config.log_level,
    })?;
    let connects = connect_options(&config.db).options([("milestones.audit_reseal", "1")]);
    let db = pool_options(&config.db).connect_lazy_with(connects);
    migrate::prepare(&db, false).await?;
    let fields = [
        SealedColumn::of_account(MCP_UNDO_FIELD, "id", "owner_id"),
        SealedColumn::of_account(AUDIT_PEER_FIELD, "id", "actor_id"),
        SealedColumn::of_account(
            INVITATION_HANDLE_FIELD,
            "row(space_id, account_id)",
            "account_id",
        ),
    ];
    let report = rsauth::reseal(&db, &rsauth::sealer(encryption, "milestones"), &fields).await;
    db.close().await;
    if report?.finished() {
        Ok(())
    } else {
        Err("api.reseal.remaining".into())
    }
}

/// Ends temporary access and resets encrypted histories in a restored installation.
pub async fn finish_restore() -> Result<(), BoxError> {
    let config = milestones_database::DbConfig::parse(&Env::load())?;
    let db = milestones_database::create_pool(&config);
    milestones_database::operations::restore::end_access(&db).await
}

fn auth_config(env: &Env) -> Result<AuthConfig, BoxError> {
    // Without an explicit token, rsauth generates and logs one when no administrator exists.
    let mut parser = EnvParser::new(env);
    for name in ["AUTH_SETUP_TOKEN", "AUTH_ENCRYPTION_KEY"] {
        if env.get(name).is_none() {
            parser.reject(name);
        }
    }
    parser.finish("api.auth.env.invalid")?;
    Ok(AuthConfig::parse(env.vars())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_stable_secrets_before_connecting() {
        let env = Env::from([("AUTH_SETUP_TOKEN", "  ")]);
        let error = auth_config(&env).expect_err("missing secrets");
        assert_eq!(
            error.to_string(),
            "api.auth.env.invalid AUTH_SETUP_TOKEN, AUTH_ENCRYPTION_KEY"
        );
    }

    fn oidc_config(methods: &str, issuer: &str, client_id: &str) -> Result<AuthConfig, BoxError> {
        use rsauth::ports::{RandomTokens, TokenIssuer};
        use rsauth::testing::Fakes;

        let setup = RandomTokens.issue().0;
        let key = RandomTokens.issue().0;
        auth_config(&Env::from([
            ("AUTH_SETUP_TOKEN", setup.expose()),
            ("AUTH_ENCRYPTION_KEY", key.expose()),
            ("AUTH_OPAQUE_KEY", Fakes::SETUP),
            ("AUTH_PUBLIC_URL", "https://planner.example.com"),
            ("AUTH_METHODS", methods),
            ("AUTH_OIDC_ISSUER", issuer),
            ("AUTH_OIDC_CLIENT_ID", client_id),
        ]))
    }

    #[cfg(not(feature = "oidc"))]
    #[test]
    fn rejects_oidc_without_compiled_support() {
        let error = oidc_config("password,oidc", rsauth::testing::FAKE_ISSUER, "milestones")
            .expect_err("OIDC is unavailable in this build");
        let invalid = error
            .downcast_ref::<rsauth::ConfigError>()
            .expect("RSAuth configuration error");
        assert_eq!(invalid.fields, ["AUTH_METHODS"]);
    }

    #[cfg(feature = "oidc")]
    #[test]
    fn oidc_requires_explicit_activation_and_complete_provider_settings() {
        use rsauth::testing::FAKE_ISSUER;
        use rsauth::{AuthMethod, NewAccounts};

        let password = oidc_config("password", "", "").expect("password only");
        assert!(password.oidc().is_none());
        assert!(oidc_config("password", FAKE_ISSUER, "milestones").is_err());
        let methods = "password,oidc";
        assert!(oidc_config(methods, FAKE_ISSUER, "").is_err());
        assert!(oidc_config(methods, "invalid", "milestones").is_err());
        let both = oidc_config(methods, FAKE_ISSUER, "milestones").expect("both methods");
        assert!(both.enabled(AuthMethod::Password));
        let provider = both.oidc().expect("provider enabled");
        assert_eq!(provider.issuer(), FAKE_ISSUER);
        assert_eq!(provider.client_id(), "milestones");
        assert_eq!(provider.new_accounts(), NewAccounts::Pending);
    }
}
