use std::fmt;
use std::str::FromStr;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use milestones_core::{DomainError, DomainResult};
use url::Url;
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
        let aad = context(owner, provider, model, base_url);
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

    pub(crate) fn open(
        &self,
        owner: Uuid,
        provider: &str,
        model: &str,
        base_url: Option<&str>,
        envelope: &[u8],
    ) -> Option<Zeroizing<Vec<u8>>> {
        // Version, nonce and authentication tag add 41 bytes to a 1..=2048 byte key.
        if envelope.first() != Some(&1) || !(42..=2089).contains(&envelope.len()) {
            return None;
        }
        let nonce = XNonce::try_from(&envelope[1..25]).ok()?;
        let cipher = XChaCha20Poly1305::new_from_slice(&self.0[..]).ok()?;
        let aad = context(owner, provider, model, base_url);
        cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &envelope[25..],
                    aad: aad.as_bytes(),
                },
            )
            .ok()
            .map(Zeroizing::new)
    }
}

fn context(owner: Uuid, provider: &str, model: &str, base_url: Option<&str>) -> String {
    format!(
        "milestones.ai.v1\0{owner}\0{provider}\0{model}\0{}",
        base_url.unwrap_or_default()
    )
}

pub(crate) fn normalize(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.len() > 512
        || !raw.bytes().all(|b| b.is_ascii_graphic())
        || raw.contains(['@', '\\', '%', '?', '#'])
        || raw
            .split_once("://")
            .is_none_or(|(_, host)| host.starts_with('/'))
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 512
        || !url
            .path()
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._-~".contains(&c))
    {
        return None;
    }
    Some(url.as_str().trim_end_matches('/').to_owned())
}

/// Only administrator-defined bases may receive compatible-provider requests.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ProviderEndpoints(Vec<String>);

impl fmt::Debug for ProviderEndpoints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ProviderEndpoints")
            .field(&self.0.len())
            .finish()
    }
}

impl FromStr for ProviderEndpoints {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.trim().is_empty() {
            return Ok(Self::default());
        }
        let mut entries = Vec::new();
        for raw in value.split(',') {
            if raw.contains('*') || raw.split('/').any(|part| matches!(part, "." | "..")) {
                return Err(());
            }
            let base = normalize(raw).ok_or(())?;
            let url = Url::parse(&base).map_err(|_| ())?;
            if url.scheme() == "http" && private_address(&url).is_none() {
                return Err(());
            }
            entries.push(base);
        }
        Ok(Self(entries))
    }
}

impl ProviderEndpoints {
    pub(crate) fn permits(&self, base: &str) -> bool {
        self.0.iter().any(|allowed| allowed == base)
    }
}

/// No DNS for plaintext. Dial this exact literal address.
pub(crate) fn private_address(url: &Url) -> Option<std::net::IpAddr> {
    match url.host()? {
        url::Host::Ipv4(ip) if ip.is_loopback() || ip.is_private() => Some(ip.into()),
        url::Host::Ipv6(ip) if ip.is_loopback() || ip.is_unique_local() => Some(ip.into()),
        _ => None,
    }
}
