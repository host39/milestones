use std::sync::Arc;

use axum::extract::FromRef;
use milestones_core::domains::taskies::TaskiesRepository;
use milestones_database::DbPool;
use milestones_database::repositories::{PgAuditRepository, PgJobRepository};
use milestones_planning::Planning;

use crate::config::AppConfig;

/// Shared state handed to every handler via `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    pub(crate) backups: Option<crate::storage::backups::Exporter>,
    pub audit: PgAuditRepository,
    pub attachments: Option<Arc<crate::LocalAttachments>>,
    pub config: Arc<AppConfig>,
    pub db: DbPool,
    pub(crate) encryption: Arc<crate::sealed::Encryption>,
    pub jobs: PgJobRepository,
    pub(crate) provider_slots: Arc<crate::admission::Queue>,
    pub(crate) mcp: Arc<crate::routes::mcp::Mcp>,
    pub(crate) taskies: Arc<dyn TaskiesRepository>,
    pub planning: Planning,
}

impl FromRef<AppState> for Planning {
    fn from_ref(state: &AppState) -> Self {
        state.planning.clone()
    }
}
