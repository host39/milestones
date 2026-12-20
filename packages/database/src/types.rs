use std::fmt::{self, Debug};
use std::path::PathBuf;
use std::time::Duration;

use sqlx::PgPool;

/// Connection pool shared by repositories.
pub type DbPool = PgPool;

#[derive(Clone, Eq, PartialEq)]
pub struct DbConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    pub ssl: DbSsl,
    pub pool_max: u32,
    pub connection_timeout: Duration,
}

impl Debug for DbConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DbConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("username", &self.username)
            .field("password", &"[redacted]")
            .field("ssl", &self.ssl)
            .field("pool_max", &self.pool_max)
            .field("connection_timeout", &self.connection_timeout)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DbSsl {
    Disabled,
    /// Verify the server certificate and hostname, against `root_cert` when set or the bundled
    /// Mozilla roots otherwise.
    Enabled {
        root_cert: Option<PathBuf>,
    },
}

/// Credentials for the `readonly` role that `migrate` creates and grants.
#[derive(Clone, Eq, PartialEq)]
pub struct ReadonlyConfig {
    pub username: String,
    pub password: String,
}

impl Debug for ReadonlyConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadonlyConfig")
            .field("username", &self.username)
            .field("password", &"[redacted]")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_redacts_both_database_passwords() {
        let password = "sample-db-password".to_owned();
        let owner = DbConfig {
            host: "localhost".to_owned(),
            port: 5432,
            database: "milestones".to_owned(),
            username: "owner".to_owned(),
            password: password.clone(),
            ssl: DbSsl::Disabled,
            pool_max: 1,
            connection_timeout: Duration::from_secs(5),
        };
        let readonly = ReadonlyConfig {
            username: "readonly".to_owned(),
            password: password.clone(),
        };
        for output in [format!("{owner:?}"), format!("{readonly:?}")] {
            assert!(output.contains("[redacted]"));
            assert!(!output.contains(&password));
        }
    }
}
