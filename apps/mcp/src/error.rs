use rsauth::vault::VaultError;
use thiserror::Error;

/// What went wrong, for the person at the terminal or the AI client.
#[derive(Debug, Error)]
pub enum Error {
    #[error("Not signed in. Run `milestones-mcp login --server URL` in a terminal.")]
    SignedOut,
    #[error("The sign-in ended. Run `milestones-mcp login` again in a terminal.")]
    Expired,
    #[error(
        "This account is encrypted and locked here. Run `milestones-mcp unlock` in a terminal."
    )]
    Locked,
    #[error(
        "The server says that this account is no longer encrypted, so nothing was read or sent. If you turned encryption off, run `milestones-mcp login --encryption-off` in a terminal."
    )]
    NotEncrypted,
    #[error(
        "The server sent older keys than this computer has seen, so nothing was read or sent. If its administrator says that a backup was restored, run `milestones-mcp unlock --server-restored` in a terminal."
    )]
    Older,
    #[error("The server cannot be reached.")]
    Offline,
    #[error("The secret store failed: {0}. Without one, set MILESTONES_MCP_STORE=file.")]
    Store(String),
    #[error("{0}")]
    File(#[from] std::io::Error),
    #[error("{0}")]
    Vault(VaultError),
    #[error("The server sent an unexpected answer.")]
    Answer,
    #[error("{0}")]
    Refused(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<VaultError> for Error {
    fn from(error: VaultError) -> Self {
        match error {
            VaultError::Rollback => Self::Older,
            error => Self::Vault(error),
        }
    }
}

impl Error {
    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }
}
