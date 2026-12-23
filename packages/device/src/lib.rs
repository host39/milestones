//! The planning records of an unlocked encrypted account.
//!
//! The server stores only ciphertext for such an account, so its lists, search, filters and rules
//! run on the device: [`Store`] keeps the decrypted records in memory and implements the same
//! ports as `milestones-database`, and [`planning`] puts the ordinary services and routes on top.
//! A change is kept as pending until the server has it, see [`Store::pending`].

mod activity;
mod assistant;
mod attachments;
mod backup;
mod cascade;
mod dependencies;
mod fields;
mod filter;
mod goals;
mod labels;
mod notifications;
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
    AttachmentService, CopyService, DependencyService, FieldService, GoalService, LabelService,
    ProjectService, SearchService, SharingService, StatusUpdateService, ViewService, WorkService,
};
use milestones_middleware::People;
use milestones_planning::Planning;
use milestones_planning::attachments::Attachments;

pub use crate::backup::{Backup, NewFile};
use crate::outside::{NoTaskies, ServerRemoves};
pub use crate::store::{Change, Store};

/// The services behind the planning routes, over the records of `store`.
pub fn planning(store: &Store, people: People) -> Planning {
    let store = Arc::new(store.clone());
    let goals = Arc::new(GoalService::new(store.clone()));
    let projects = Arc::new(ProjectService::new(store.clone(), goals.clone()));
    let fields = Arc::new(FieldService::new(store.clone()));
    let views = Arc::new(ViewService::new(store.clone()));
    let labels = Arc::new(LabelService::new(store.clone()));
    let work = Arc::new(WorkService::new(store.clone()));
    let copies = Arc::new(CopyService {
        projects: projects.clone(),
        fields: fields.clone(),
        views: views.clone(),
        labels: labels.clone(),
        work: work.clone(),
    });
    Planning {
        assistant_replies: store.clone(),
        attachments: Some(Attachments {
            service: Arc::new(AttachmentService::new(store.clone())),
            files: Arc::new(ServerRemoves),
        }),
        changes: store.clone(),
        copies,
        dependencies: Arc::new(DependencyService::new(store.clone())),
        fields,
        goals,
        labels,
        notifications: store.clone(),
        people,
        projects,
        search: Arc::new(SearchService::new(store.clone())),
        sharing: Arc::new(SharingService::new(store.clone())),
        status_updates: Arc::new(StatusUpdateService::new(store)),
        taskies: Arc::new(NoTaskies),
        views,
        work,
    }
}
