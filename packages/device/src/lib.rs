//! The planning records of an unlocked encrypted account.
//!
//! The server stores only ciphertext for such an account, so its lists, search, filters and rules
//! run on the device: [`Store`] keeps the decrypted records in memory and implements the same
//! ports as `milestones-database`, and [`planning`] puts the ordinary services and routes on top.
//! A change is kept as pending until the server has it, see [`Store::pending`].

mod activity;
mod assistant;
mod attachments;
mod cascade;
mod dependencies;
mod fields;
mod filter;
mod goals;
mod labels;
mod outside;
mod projects;
pub mod rows;
mod search;
mod sharing;
pub mod spaces;
mod status_updates;
mod store;
mod table;
mod upkeep;
mod views;
mod work;

use std::sync::Arc;

use milestones_core::{
    AttachmentService, DependencyService, FieldService, GoalService, LabelService, ProjectService,
    SearchService, SharingService, StatusUpdateService, ViewService, WorkService,
};
use milestones_middleware::People;
use milestones_planning::Planning;
use milestones_planning::attachments::Attachments;

use crate::outside::{NoNotifications, NoTaskies, ServerRemoves};
pub use crate::store::{Change, Store};

/// The services behind the planning routes, over the records of `store`.
pub fn planning(store: &Store, people: People) -> Planning {
    let store = Arc::new(store.clone());
    let goals = Arc::new(GoalService::new(store.clone()));
    Planning {
        assistant_replies: store.clone(),
        attachments: Some(Attachments {
            service: Arc::new(AttachmentService::new(store.clone())),
            files: Arc::new(ServerRemoves),
        }),
        changes: store.clone(),
        dependencies: Arc::new(DependencyService::new(store.clone())),
        fields: Arc::new(FieldService::new(store.clone())),
        goals: goals.clone(),
        labels: Arc::new(LabelService::new(store.clone())),
        notifications: Arc::new(NoNotifications),
        people,
        projects: Arc::new(ProjectService::new(store.clone(), goals)),
        search: Arc::new(SearchService::new(store.clone())),
        sharing: Arc::new(SharingService::new(store.clone())),
        status_updates: Arc::new(StatusUpdateService::new(store.clone())),
        taskies: Arc::new(NoTaskies),
        views: Arc::new(ViewService::new(store.clone())),
        work: Arc::new(WorkService::new(store)),
    }
}
