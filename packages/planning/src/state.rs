use std::sync::Arc;

use milestones_core::domains::taskies::TaskiesDetails;
use milestones_core::{
    AssistantReplyRepository, ChangeRepository, CopyService, DependencyService, FieldService,
    GoalService, LabelService, NotificationRepository, ProjectService, SearchService,
    SharingService, StatusUpdateService, ViewService, WorkService,
};
use milestones_middleware::People;

use crate::attachments::Attachments;

/// The services behind the planning routes.
#[derive(Clone)]
pub struct Planning {
    pub assistant_replies: Arc<dyn AssistantReplyRepository>,
    /// `None` on a server without storage.
    pub attachments: Option<Attachments>,
    pub changes: Arc<dyn ChangeRepository>,
    pub copies: Arc<CopyService>,
    pub dependencies: Arc<DependencyService>,
    pub fields: Arc<FieldService>,
    pub goals: Arc<GoalService>,
    pub labels: Arc<LabelService>,
    pub notifications: Arc<dyn NotificationRepository>,
    pub people: People,
    pub projects: Arc<ProjectService>,
    pub search: Arc<SearchService>,
    pub sharing: Arc<SharingService>,
    pub status_updates: Arc<StatusUpdateService>,
    pub taskies: Arc<dyn TaskiesDetails>,
    pub views: Arc<ViewService>,
    pub work: Arc<WorkService>,
}
