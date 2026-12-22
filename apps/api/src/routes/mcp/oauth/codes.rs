use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use milestones_middleware::{Connection, Connections, random_code};
use rsauth::base64url::encode;
use sha2::{Digest, Sha256};

const LIFETIME: Duration = Duration::from_secs(60);
const MAX_PENDING: usize = 256;

/// The request that a code answers. The exchange must repeat it.
pub(super) struct Approved {
    pub client_id: String,
    pub redirect_uri: String,
    pub challenge: String,
}

type Pending = HashMap<[u8; 32], (Approved, Connection)>;

/// Single-use authorization codes of this process. Several API processes need sticky routing for
/// the minute between approval and exchange.
#[derive(Clone, Default)]
pub(super) struct Codes(Arc<Mutex<Pending>>);

impl Codes {
    fn pending(&self) -> std::sync::MutexGuard<'_, Pending> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Return a code, or the connection again when too many codes are waiting.
    pub fn issue(
        &self,
        connections: &Connections,
        approved: Approved,
        connection: Connection,
    ) -> Result<String, Box<Connection>> {
        let code = random_code();
        let key = hash(&code);
        {
            let mut pending = self.pending();
            if pending.len() == MAX_PENDING {
                return Err(Box::new(connection));
            }
            pending.insert(key, (approved, connection));
        }
        // The token exists already, so revoke it when nobody collects it.
        let (codes, connections) = (self.clone(), connections.clone());
        tokio::spawn(async move {
            tokio::time::sleep(LIFETIME).await;
            let unused = codes.pending().remove(&key);
            if let Some((_, connection)) = unused {
                connections.disconnect(&connection).await;
            }
        });
        Ok(code)
    }

    pub fn take(&self, code: &str) -> Option<(Approved, Connection)> {
        self.pending().remove(&hash(code))
    }
}

fn hash(code: &str) -> [u8; 32] {
    Sha256::digest(code).into()
}

/// The S256 check of RFC 7636.
pub(super) fn proves(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len()) && encode(&Sha256::digest(verifier)) == challenge
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_keys_follow_rfc_7636() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(proves(verifier, challenge));
        assert!(!proves(&verifier.replace('d', "e"), challenge));
        assert!(!proves("short", &encode(&Sha256::digest("short"))));
    }
}
