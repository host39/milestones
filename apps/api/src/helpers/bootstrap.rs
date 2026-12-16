//! Composition root shared by the long-running server and Lambda.

use std::time::Duration;

use axum::Router;
use milestones_core::BoxError;
use milestones_database::{DbPool, Env, EnvParser};
use milestones_logger::LoggerOptions;
use rsauth::{AuthConfig, RsAuth};
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::{AppDependencies, create_app};

pub struct ApiContext {
    pub config: AppConfig,
    pub app: Router,
    pub db: DbPool,
    auth: RsAuth,
}

impl ApiContext {
    /// Builds the context once. The provider checks its schema here but never migrates it.
    pub async fn create() -> Result<Self, BoxError> {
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
        let app = create_app(AppDependencies {
            config: config.clone(),
            db: db.clone(),
            auth: auth.clone(),
        });

        Ok(Self {
            config,
            app,
            db,
            auth,
        })
    }

    /// Purge expired sessions and sign-in failures on long-running servers only.
    pub fn purge_hourly(&self) -> JoinHandle<()> {
        let service = self.auth.service().clone();
        tokio::spawn(async move {
            let mut hourly = tokio::time::interval(Duration::from_secs(3600));
            loop {
                hourly.tick().await;
                if let Err(error) = service.purge().await {
                    tracing::warn!(error = %error, "api.auth.purge-failed");
                }
            }
        })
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
}
