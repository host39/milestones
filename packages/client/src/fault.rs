use axum::response::IntoResponse;
use milestones_contracts::ErrorResponse;
use milestones_core::DomainError;
use milestones_middleware::HttpError;
use rsauth::vault::VaultError;
use serde_json::Value;

use crate::keys::KeyCheck;
use crate::server::Reply;

/// Why something did not work.
#[derive(Debug)]
pub enum Fault {
    /// No answer from the server. The change may have arrived.
    Offline,
    /// The server refused, with its own error.
    Refused(Reply),
    /// A key or a sealed record is not what it should be.
    Vault(VaultError),
    Domain(DomainError),
    /// Someone's key has to be accepted first, see [`crate::Engine::accept_key`].
    Key(KeyCheck),
    /// The server answered something else than its contract says.
    Answer(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.code())
    }
}

impl std::error::Error for Fault {}

/// Why a secret or a vault was refused, for an app to explain.
pub fn vault_code(error: &VaultError) -> &'static str {
    match error {
        VaultError::WrongSecret | VaultError::MissingSlot => "WRONG_SECRET",
        VaultError::StalePassword => "STALE_PASSWORD",
        VaultError::RecoveryTypo => "RECOVERY_KEY_TYPO",
        VaultError::WeakPassphrase(_) => "WEAK_PASSPHRASE",
        VaultError::NoPrf => "SECURITY_KEY_UNSUPPORTED",
        VaultError::Rollback | VaultError::Restored => "ENCRYPTION_ROLLBACK",
        VaultError::StartedOver => "ENCRYPTION_STARTED_OVER",
        VaultError::EndToEnd => "ONLY_MY_DEVICES",
        VaultError::Unproven => "ENCRYPTION_UNPROVEN",
        _ => "ENCRYPTION_FAILED",
    }
}

fn key_code(check: &KeyCheck) -> &'static str {
    if check.standing == "changed" {
        "KEY_CHANGED"
    } else if check.is_accepted() {
        "KEY_CONFIRM"
    } else {
        "KEY_NEW"
    }
}

impl Fault {
    pub fn code(&self) -> String {
        match self {
            Self::Offline => "OFFLINE".to_owned(),
            Self::Refused(reply) => reply.code().unwrap_or("INTERNAL_ERROR").to_owned(),
            Self::Vault(error) => vault_code(error).to_owned(),
            Self::Domain(error) => error.code().to_owned(),
            Self::Key(check) => key_code(check).to_owned(),
            Self::Answer(_) => "INTERNAL_ERROR".to_owned(),
        }
    }

    pub(crate) fn rule(message: &str, code: &'static str) -> Self {
        Self::Domain(DomainError::business_rule(message, code))
    }

    /// Another device was faster, or replaced a key: read the server again and repeat the change.
    pub(crate) fn is_behind(&self) -> bool {
        matches!(
            self.code().as_str(),
            "SEALED_CONFLICT" | "ENCRYPTION_KEY_REPLACED" | "SHARING_CONFLICT"
        )
    }

    /// What this device asked for cannot be done, now or on another try with the same content.
    pub(crate) fn is_refusal(&self) -> bool {
        match self {
            Self::Refused(reply) => matches!(reply.status, 400 | 403 | 404 | 413 | 422),
            Self::Domain(_) => true,
            _ => false,
        }
    }

    pub(crate) fn is_missing(&self) -> bool {
        matches!(self, Self::Refused(reply) if reply.status == 404)
    }

    /// A busy proxy may return just the status. Keep named account and history errors.
    pub(crate) fn is_temporary_read(&self) -> bool {
        let Self::Refused(reply) = self else {
            return false;
        };
        matches!(reply.status, 429 | 503)
            && matches!(
                reply.code(),
                None | Some("TEMPORARILY_UNAVAILABLE" | "RATE_LIMITED")
            )
    }

    /// The code and the message for an app that unlocks an account or changes its keys.
    pub async fn explain(self) -> (String, String) {
        if let Self::Vault(error) = self {
            return (vault_code(&error).to_owned(), error.to_string());
        }
        (self.code(), self.message().await)
    }

    /// What to tell a person.
    pub async fn message(self) -> String {
        let reply = self.into_reply().await;
        let body: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
        let message = body["error"].as_str().unwrap_or("The server refused this.");
        message.to_owned()
    }

    /// What the planning routes would answer.
    pub async fn into_reply(self) -> Reply {
        let (status, message, code) = match self {
            Self::Refused(reply) => return reply,
            Self::Domain(error) => {
                return Reply::read(HttpError::from(error).into_response()).await;
            }
            Self::Key(check) => {
                return Reply::json(
                    409,
                    &serde_json::json!({
                        "error": "Compare the code with this person, then accept their key.",
                        "code": key_code(&check),
                        "details": { "key": check },
                    }),
                );
            }
            Self::Offline => (503, "The server cannot be reached.".to_owned(), "OFFLINE"),
            Self::Vault(error) => (409, error.to_string(), vault_code(&error)),
            Self::Answer(error) => {
                tracing::error!(error, "client.server.answer.invalid");
                (500, "Internal server error".to_owned(), "INTERNAL_ERROR")
            }
        };
        Reply::error(status, message, code)
    }
}

impl From<VaultError> for Fault {
    fn from(error: VaultError) -> Self {
        Self::Vault(error)
    }
}

impl From<DomainError> for Fault {
    fn from(error: DomainError) -> Self {
        Self::Domain(error)
    }
}

impl From<serde_json::Error> for Fault {
    fn from(error: serde_json::Error) -> Self {
        Self::Answer(error.to_string())
    }
}

impl Reply {
    pub(crate) fn error(status: u16, message: String, code: &str) -> Self {
        let body = ErrorResponse::new(message, code);
        Self::json(status, &serde_json::json!(body))
    }

    pub(crate) fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: body.to_string().into_bytes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_reads_exclude_session_vault_and_history_errors() {
        for (status, code) in [
            (401, "UNAUTHORIZED"),
            (403, "FORBIDDEN"),
            (503, "ENCRYPTION_UNAVAILABLE"),
            (409, "SHARING_CONFLICT"),
            (409, "SEALED_HISTORY_CHANGED"),
        ] {
            let fault = Fault::Refused(Reply::error(status, String::new(), code));
            assert!(!fault.is_temporary_read());
        }
        assert!(!Fault::Offline.is_temporary_read());
    }
}
