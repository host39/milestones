use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use axum::http::HeaderValue;
use serde::Deserialize;
use url::Url;
use zeroize::Zeroizing;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSettings {
    pub(crate) provider: &'static str,
    pub(crate) model: String,
    pub(crate) destination: String,
    pub(crate) authorization: Option<HeaderValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderFile {
    provider: String,
    model: String,
    endpoint: Option<String>,
    api_key: Option<String>,
}

pub(super) const OPENAI_ORIGIN: &str = "https://api.openai.com";
pub(super) const ANTHROPIC_ORIGIN: &str = "https://api.anthropic.com";

const MAX_FILE: u64 = 16 * 1024;

impl ProviderSettings {
    pub(crate) fn load(path: &Path) -> Result<Self, &'static str> {
        if !fs::metadata(path).is_ok_and(|file| file.is_file() && file.len() <= MAX_FILE) {
            return Err("AI_PROVIDER_CONFIG_FILE (readable JSON file up to 16 KiB)");
        }
        let mut bytes = Zeroizing::new(Vec::new());
        File::open(path)
            .and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes))
            .map_err(|_| "AI_PROVIDER_CONFIG_FILE (readable JSON file)")?;
        if bytes.len() as u64 > MAX_FILE {
            return Err("AI_PROVIDER_CONFIG_FILE (JSON file up to 16 KiB)");
        }
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        let ProviderFile {
            provider,
            model,
            endpoint,
            api_key,
        } = serde_json::from_slice(bytes).map_err(
            |_| "AI_PROVIDER_CONFIG_FILE (JSON fields: provider, model, endpoint, apiKey)",
        )?;
        let api_key = api_key.map(Zeroizing::new);
        let (provider, destination) = match provider.as_str() {
            "openai" if endpoint.is_none() => ("openai", format!("{OPENAI_ORIGIN}/v1")),
            "anthropic" if endpoint.is_none() => ("anthropic", format!("{ANTHROPIC_ORIGIN}/v1")),
            "openai" | "anthropic" => {
                return Err("AI_PROVIDER_CONFIG_FILE (omit endpoint for openai or anthropic)");
            }
            "openai-compatible" => (
                "openai-compatible",
                endpoint
                    .as_deref()
                    .and_then(normalize)
                    .ok_or("AI_PROVIDER_CONFIG_FILE (endpoint for openai-compatible)")?,
            ),
            _ => {
                return Err(
                    "AI_PROVIDER_CONFIG_FILE (provider: openai, anthropic or openai-compatible)",
                );
            }
        };
        if !valid_model(&model) {
            return Err("AI_PROVIDER_CONFIG_FILE (model)");
        }
        let url = Url::parse(&destination).map_err(|_| "AI_PROVIDER_CONFIG_FILE (endpoint)")?;
        if url.scheme() == "http" && (api_key.is_some() || private_address(&url).is_none()) {
            return Err(
                "AI_PROVIDER_CONFIG_FILE (use HTTPS with credentials or keyless HTTP on a literal private or loopback address)",
            );
        }
        let authorization = match api_key {
            Some(secret)
                if (1..=2048).contains(&secret.len())
                    && secret.bytes().all(|byte| byte.is_ascii_graphic()) =>
            {
                let api_key = if provider == "anthropic" {
                    secret
                } else {
                    Zeroizing::new(format!("Bearer {}", secret.as_str()))
                };
                let mut header = HeaderValue::from_str(&api_key)
                    .map_err(|_| "AI_PROVIDER_CONFIG_FILE (apiKey)")?;
                header.set_sensitive(true);
                Some(header)
            }
            None if provider == "openai-compatible" => None,
            _ => return Err("AI_PROVIDER_CONFIG_FILE (apiKey)"),
        };
        Ok(Self {
            provider,
            model,
            destination,
            authorization,
        })
    }
}

pub(crate) fn valid_model(model: &str) -> bool {
    (1..=128).contains(&model.len())
        && !matches!(model, "." | "..")
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:/-".contains(&byte))
}

pub(crate) fn normalize(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.len() > 512
        || !raw.bytes().all(|b| b.is_ascii_graphic())
        || raw.contains(['@', '\\', '%', '?', '#'])
        || raw.split('/').any(|part| matches!(part, "." | ".."))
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

/// No DNS for plaintext. Dial this exact literal address.
pub(crate) fn private_address(url: &Url) -> Option<std::net::IpAddr> {
    match url.host()? {
        url::Host::Ipv4(ip) if ip.is_loopback() || ip.is_private() => Some(ip.into()),
        url::Host::Ipv6(ip) if ip.is_loopback() || ip.is_unique_local() => Some(ip.into()),
        _ => None,
    }
}
