//! HTTP adapter: builds the axum app from its dependencies.
//!
//! Entrypoints live in `src/bin/` (`server` by default, `lambda` behind the `lambda` feature) and
//! get their dependencies from [`helpers::bootstrap::ApiContext::create`], the composition root.
//! Route handlers never wire services themselves.

pub mod config;
pub mod helpers;
pub mod routes;
mod storage;
pub use crate::storage::LocalAttachments;

use std::sync::Arc;

use axum::Router;
use axum::middleware::from_fn;
use milestones_core::{DependencyService, GoalService, LabelService, ProjectService, WorkService};
use milestones_database::DbPool;
use milestones_database::repositories::{
    PgDependencyRepository, PgGoalRepository, PgLabelRepository, PgProjectRepository,
    PgWorkRepository,
};
use milestones_middleware::{CorsOptions, cors, not_found, request_id, request_logger};
use rsauth::RsAuth;

pub use crate::config::{AppConfig, AppState};

pub struct AppDependencies {
    pub config: AppConfig,
    pub db: DbPool,
    pub auth: RsAuth,
    pub attachments: Option<Arc<LocalAttachments>>,
}

pub fn create_app(dependencies: AppDependencies) -> Router {
    let AppDependencies {
        config,
        db,
        auth,
        attachments,
    } = dependencies;
    let cors_options = CorsOptions {
        allow_localhost: config.environment.is_local(),
        allowed_origins: config.cors_allowed_origins.clone(),
    };
    let dependencies = Arc::new(DependencyService::new(Arc::new(
        PgDependencyRepository::new(db.clone()),
    )));
    let goals = Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
        db.clone(),
    ))));
    let labels = Arc::new(LabelService::new(Arc::new(PgLabelRepository::new(
        db.clone(),
    ))));
    let projects = Arc::new(ProjectService::new(
        Arc::new(PgProjectRepository::new(db.clone())),
        Arc::clone(&goals),
    ));
    let work = Arc::new(WorkService::new(Arc::new(PgWorkRepository::new(
        db.clone(),
    ))));
    let state = AppState {
        attachments,
        config: Arc::new(config),
        dependencies,
        goals,
        labels,
        projects,
        work,
        db,
    };

    let (router, openapi) = routes::router(&auth).split_for_parts();

    // `layer` wraps everything added before it, so the last layer is the outermost.
    router
        .merge(routes::docs::router(openapi))
        .fallback(not_found)
        .layer(from_fn(request_logger))
        .layer(from_fn(request_id))
        .layer(cors(cors_options))
        .with_state(state)
}
