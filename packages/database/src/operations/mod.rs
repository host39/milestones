//! PostgreSQL migrations, role grants and local seed commands.

pub mod describe;
pub mod migrate;
pub mod readonly;
pub mod restore;

use milestones_core::{BoxError, Environment, LogLevel};
use milestones_logger::LoggerOptions;

use crate::env::{Env, EnvParser};

/// Parses `ENVIRONMENT` and `LOG_LEVEL` and installs the logger for a one-shot binary.
pub fn start(env: &Env) -> Result<Environment, BoxError> {
    let mut parser = EnvParser::new(env);
    let environment = parser.parse::<Environment>("ENVIRONMENT");
    let level = parser.parse_or("LOG_LEVEL", LogLevel::Info);
    parser.finish("database.env.invalid")?;
    milestones_logger::init(LoggerOptions { environment, level })?;
    Ok(environment)
}
