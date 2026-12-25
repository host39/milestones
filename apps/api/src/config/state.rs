use std::sync::Arc;

use milestones_core::domains::taskies::TaskiesRepository;
use milestones_database::DbPool;
use milestones_database::repositories::{PgAuditRepository, PgChangeRepository, PgJobRepository};
use milestones_middleware::People;

use crate::config::AppConfig;

/// Shared state handed to every handler via `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    pub audit: PgAuditRepository,
    pub attachments: Option<Arc<crate::LocalAttachments>>,
    pub config: Arc<AppConfig>,
    pub db: DbPool,
    pub(crate) encryption: Arc<crate::sealed::Encryption>,
    pub(crate) hosted: Arc<crate::hosted::Hosted>,
    pub jobs: PgJobRepository,
    pub(crate) provider_slots: Arc<crate::admission::Queue>,
    pub(crate) mcp: Arc<crate::routes::mcp::Mcp>,
    pub(crate) taskies: Arc<dyn TaskiesRepository>,
    pub(crate) changes: Arc<PgChangeRepository>,
    pub(crate) people: People,
}
