use std::sync::Arc;

use milestones_core::domains::taskies::TaskiesRepository;
use milestones_core::{
    ChangeRepository, DependencyService, FieldService, GoalService, LabelService,
    NotificationRepository, ProjectService, SearchService, SharingService, StatusUpdateService,
    ViewService, WorkService,
};
use milestones_database::DbPool;
use milestones_database::repositories::{PgAuditRepository, PgJobRepository};
use milestones_middleware::People;

use crate::config::AppConfig;

/// Shared state handed to every handler via `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    pub(crate) backups: Option<crate::storage::backups::Exporter>,
    pub audit: PgAuditRepository,
    pub attachments: Option<Arc<crate::LocalAttachments>>,
    pub changes: Arc<dyn ChangeRepository>,
    pub config: Arc<AppConfig>,
    pub db: DbPool,
    pub dependencies: Arc<DependencyService>,
    pub fields: Arc<FieldService>,
    pub goals: Arc<GoalService>,
    pub jobs: PgJobRepository,
    pub(crate) provider_slots: Arc<tokio::sync::Semaphore>,
    pub labels: Arc<LabelService>,
    pub(crate) mcp: Arc<crate::routes::mcp::Mcp>,
    pub notifications: Arc<dyn NotificationRepository>,
    pub people: People,
    pub projects: Arc<ProjectService>,
    pub search: Arc<SearchService>,
    pub sharing: Arc<SharingService>,
    pub status_updates: Arc<StatusUpdateService>,
    pub(crate) taskies: Arc<dyn TaskiesRepository>,
    pub views: Arc<ViewService>,
    pub work: Arc<WorkService>,
}
