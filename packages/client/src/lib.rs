//! An encrypted account on a device (ADR-006).
//!
//! [`Engine`] holds the keys and the decrypted records of an unlocked account. It answers the same
//! planning requests as the server, seals every change before it leaves, and reads the changes of
//! other devices. The app brings the transport ([`Server`]) and asks the person for secrets.

mod assistant;
mod backup;
mod bridge;
mod engine;
mod fault;
mod files;
#[cfg(not(target_family = "wasm"))]
mod folder;
mod keys;
mod problem;
mod recovery;
mod server;
mod share;
mod state;
mod sync;
mod taskies;
mod vault;
mod ways;

pub use crate::backup::{AssistantBackup, BackupChoice, check_backup_size, check_saved_backup};
pub use crate::bridge::Bridge;
pub use crate::engine::{Engine, Me};
pub use crate::fault::{Fault, vault_code};
pub use crate::files::{Download, RetainedGoalAttachment};
#[cfg(not(target_family = "wasm"))]
pub use crate::folder::Folder;
pub use crate::keys::{KeyCheck, Seen, SpaceSnapshot};
pub use crate::problem::Problem;
pub use crate::server::{Call, Payload, Reply, Server};
pub use crate::ways::{Unlock, Way, unlock_slots};
pub use rsauth::vault::{Access, Memory};

/// Fills `bytes` from the platform's secure generator.
pub(crate) fn random(bytes: &mut [u8]) {
    // Without a generator nothing can be encrypted at all.
    getrandom::fill(bytes).expect("the platform has a secure random generator");
}
