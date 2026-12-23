//! An encrypted account on a device (ADR-006).
//!
//! [`Engine`] holds the keys and the decrypted records of an unlocked account. It answers the same
//! planning requests as the server, seals every change before it leaves, and reads the changes of
//! other devices. The app brings the transport ([`Server`]) and asks the person for secrets.

mod assistant;
mod backup;
mod convert;
mod engine;
mod fault;
mod files;
mod keys;
mod problem;
mod server;
mod share;
mod state;
mod sync;

pub use crate::backup::BackupChoice;
pub use crate::engine::{Engine, Me};
pub use crate::fault::Fault;
pub use crate::files::Download;
pub use crate::keys::{KeyCheck, Seen};
pub use crate::problem::Problem;
pub use crate::server::{Call, Payload, Reply, Server};

/// Fills `bytes` from the platform's secure generator.
pub(crate) fn random(bytes: &mut [u8]) {
    // Without a generator nothing can be encrypted at all.
    getrandom::fill(bytes).expect("the platform has a secure random generator");
}
