//! `milestones-mcp`: Milestones for AI clients that start a local program (ADR-007).
//!
//! It opens encrypted records in this process and runs the planning tools on this computer.

mod backups;
mod changes;
pub mod commands;
mod device;
mod error;
mod http;
mod profile;
mod serve;
mod signin;

pub use crate::device::Device;
pub use crate::error::{Error, Result};
pub use crate::http::Http;
pub use crate::profile::{Access, Account, Location, Profile};
pub use crate::serve::Bridge;

pub use crate::changes::{Change, Changes};
