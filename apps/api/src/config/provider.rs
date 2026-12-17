use std::fmt;
use std::str::FromStr;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use milestones_core::{DomainError, DomainResult};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Eq, PartialEq)]
pub struct ProviderKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for ProviderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProviderKey([redacted])")
    }
}

impl FromStr for ProviderKey {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut key = Zeroizing::new([0; 32]);
        hex::decode_to_slice(value, &mut key[..]).map_err(|_| ())?;
        if key.iter().all(|&byte| byte == key[0]) {
            return Err(());
        }
        Ok(Self(key))
    }
}

impl ProviderKey {
    /// Version byte, 24-byte random nonce, authenticated ciphertext with tag.
    /// NUL-separated context fields are validated ASCII without controls.
    pub(crate) fn seal(
        &self,
        owner: Uuid,
        provider: &str,
        model: &str,
        base_url: Option<&str>,
        key: &str,
    ) -> DomainResult<Vec<u8>> {
        let failed = || DomainError::internal("providers.seal.failed", "Encryption unavailable");
        let cipher = XChaCha20Poly1305::new_from_slice(&self.0[..]).map_err(|_| failed())?;
        let mut nonce = XNonce::default();
        getrandom::fill(&mut nonce[..]).map_err(|_| failed())?;
        let aad = format!(
            "milestones.ai.v1\0{owner}\0{provider}\0{model}\0{}",
            base_url.unwrap_or_default()
        );
        let sealed = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: key.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| failed())?;
        let mut envelope = vec![1];
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&sealed);
        Ok(envelope)
    }
}
