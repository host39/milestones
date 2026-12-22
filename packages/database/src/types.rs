use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use sqlx::PgPool;

/// Connection pool shared by repositories.
pub type DbPool = PgPool;

/// `Debug` prints the password as `[redacted]`, so a logged config never carries it.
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DbSsl {
    Disabled,
    /// Verify the server certificate and hostname, against `root_cert` when set or the bundled
    /// Mozilla roots otherwise.
    Enabled {
        root_cert: Option<PathBuf>,
    },
}

/// Credentials for the `readonly` role that `migrate` creates and grants. `Debug` hides the
/// password.
#[derive(Clone, Eq, PartialEq)]
pub struct ReadonlyConfig {
    pub username: String,
    pub password: String,
}

/// What `Debug` prints in place of a password.
const REDACTED: &str = "[redacted]";

impl fmt::Debug for DbConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DbConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("username", &self.username)
            .field("password", &REDACTED)
            .field("ssl", &self.ssl)
            .field("pool_max", &self.pool_max)
            .field("connection_timeout", &self.connection_timeout)
            .finish()
    }
}

impl fmt::Debug for ReadonlyConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadonlyConfig")
            .field("username", &self.username)
            .field("password", &REDACTED)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn debug_hides_passwords() {
        let config = DbConfig {
            host: "localhost".to_owned(),
            port: 5432,
            database: "milestones".to_owned(),
            username: "postgres".to_owned(),
            password: "db-secret".to_owned(),
            ssl: DbSsl::Disabled,
            pool_max: 1,
            connection_timeout: Duration::from_secs(1),
        };
        let readonly = ReadonlyConfig {
            username: "readonly".to_owned(),
            password: "readonly-secret".to_owned(),
        };
        let printed = format!("{config:?} {readonly:?}");
        assert!(!printed.contains("secret"), "{printed}");
        assert_eq!(printed.matches(REDACTED).count(), 2);
        assert!(printed.contains("localhost"));
    }
}
