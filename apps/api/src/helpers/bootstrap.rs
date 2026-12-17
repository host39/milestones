//! Composition root shared by the long-running server and Lambda.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use milestones_core::BoxError;
use milestones_database::{DbPool, Env, EnvParser};
use milestones_logger::LoggerOptions;
use rsauth::{AuthConfig, RsAuth};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::helpers::jobs::Runner;
use crate::{AppDependencies, LocalAttachments, create_app};

pub enum Runtime {
    Server,
    Lambda,
}

impl Runtime {
    pub(crate) fn stream_shutdown(&self) -> Option<watch::Sender<bool>> {
        match self {
            Self::Server => Some(watch::Sender::new(false)),
            Self::Lambda => None,
        }
    }
}

pub struct ApiContext {
    pub stream_shutdown: Option<watch::Sender<bool>>,
    pub config: AppConfig,
    pub app: Router,
    pub db: DbPool,
    auth: RsAuth,
    attachments: Option<Arc<LocalAttachments>>,
}

impl ApiContext {
    /// Builds the context once. The provider checks its schema here but never migrates it.
    pub async fn create(runtime: Runtime) -> Result<Self, BoxError> {
        let env = Env::load();
        let config = AppConfig::parse(&env)?;
        let auth_config = auth_config(&env)?;
        milestones_logger::init(LoggerOptions {
            environment: config.environment,
            level: config.log_level,
        })?;

        let db = milestones_database::create_pool(&config.db);
        let auth = RsAuth::builder()
            .pool(db.clone())
            .config(auth_config)
            .build()
            .await?;
        let stream_shutdown = runtime.stream_shutdown();
        let attachments = match (&config.attachment_storage_root, runtime) {
            (None, _) => None,
            (Some(_), Runtime::Lambda) => return Err("api.attachments.lambda.unsupported".into()),
            (Some(path), Runtime::Server) => {
                let storage = LocalAttachments::open(path, db.clone()).await?;
                storage.reconcile().await?;
                Some(Arc::new(storage))
            }
        };
        let app = create_app(AppDependencies {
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
            db,
            auth,
        })
    }

    pub fn start_jobs(&self) -> Option<Runner> {
        let shutdown = self.stream_shutdown.as_ref()?.subscribe();
        Some(Runner::start(
            self.db.clone(),
            self.auth.service().clone(),
            self.attachments.clone(),
            self.config.audit_retention_days,
            shutdown,
        ))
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
        milestones_database::close(&self.db).await;
    }
}

fn auth_config(env: &Env) -> Result<AuthConfig, BoxError> {
    // Without an explicit token, rsauth generates and logs one when no administrator exists.
    let mut parser = EnvParser::new(env);
    for name in ["AUTH_SETUP_TOKEN", "AUTH_NAME_KEY", "AUTH_OPAQUE_SETUP"] {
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
            "api.auth.env.invalid AUTH_SETUP_TOKEN, AUTH_NAME_KEY, AUTH_OPAQUE_SETUP"
        );
    }

    fn oidc_config(methods: &str, issuer: &str, client_id: &str) -> Result<AuthConfig, BoxError> {
        use rsauth::ports::{RandomTokens, TokenIssuer};
        use rsauth::testing::Fakes;

        let setup = RandomTokens.issue().0;
        let key = RandomTokens.issue().0;
        auth_config(&Env::from([
            ("AUTH_SETUP_TOKEN", setup.expose()),
            ("AUTH_NAME_KEY", key.expose()),
            ("AUTH_OPAQUE_SETUP", Fakes::SETUP),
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

        let password = oidc_config("password", "unused", "").expect("password only");
        assert!(password.oidc().is_none());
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
