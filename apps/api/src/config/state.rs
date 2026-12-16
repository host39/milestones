use std::sync::Arc;

use milestones_core::{
    ChangeRepository, DependencyService, GoalService, LabelService, ProjectService, SearchService,
    ViewService, WorkService,
};
use milestones_database::DbPool;

use crate::config::AppConfig;

/// Shared state handed to every handler via `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    pub attachments: Option<Arc<crate::LocalAttachments>>,
    pub changes: Arc<dyn ChangeRepository>,
    pub config: Arc<AppConfig>,
    pub db: DbPool,
    pub dependencies: Arc<DependencyService>,
    pub goals: Arc<GoalService>,
    pub labels: Arc<LabelService>,
    pub projects: Arc<ProjectService>,
    pub search: Arc<SearchService>,
    pub views: Arc<ViewService>,
    pub work: Arc<WorkService>,
}
