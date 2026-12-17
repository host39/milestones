//! Fixed provider operations using the authenticated owner’s saved settings.
pub(crate) mod chat;
#[cfg(test)]
mod tests;
mod transport;

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{HeaderValue, Request, StatusCode, header};
use milestones_database::repositories::ProviderConnection;
use milestones_middleware::HttpError;
use serde::Deserialize;
use url::{Position, Url};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::config::AppConfig;

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Denied,
    Key,
    Unseal,
    Model,
    Endpoint,
    Timeout,
}

impl From<Failure> for HttpError {
    fn from(error: Failure) -> Self {
        let (status, code, message) = match error {
            Failure::Denied => (
                StatusCode::FORBIDDEN,
                "PROVIDER_ENDPOINT_DENIED",
                "This endpoint is not allowed. Ask the server administrator to enable it. API keys require HTTPS.",
            ),
            Failure::Key => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PROVIDER_KEY_REJECTED",
                "Check the provider API key and its permissions.",
            ),
            Failure::Unseal => (
                StatusCode::SERVICE_UNAVAILABLE,
                "PROVIDER_KEY_UNAVAILABLE",
                "The saved API key could not be opened.",
            ),
            Failure::Model => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PROVIDER_MODEL_UNAVAILABLE",
                "Check the model name and your access to it.",
            ),
            Failure::Endpoint => (
                StatusCode::BAD_GATEWAY,
                "PROVIDER_UNAVAILABLE",
                "The provider did not respond as expected. Check the base URL and server availability.",
            ),
            Failure::Timeout => (
                StatusCode::GATEWAY_TIMEOUT,
                "PROVIDER_TIMEOUT",
                "The provider connection timed out.",
            ),
        };
        Self::Status {
            status,
            code,
            message,
        }
    }
}

pub(crate) async fn probe(
    config: &AppConfig,
    owner: Uuid,
    provider: &str,
    saved: ProviderConnection,
) -> Result<(), HttpError> {
    let (url, request) = prepare(config, owner, provider, &saved)?;
    let body = tokio::time::timeout(Duration::from_secs(8), transport::get(&url, request))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|failure| match failure {
            // A missing catalog indicates a bad base URL, not a missing model.
            Failure::Model if provider == "openai-compatible" => Failure::Endpoint,
            other => other,
        })?;
    verify(provider, &saved.model, body)?;
    Ok(())
}

fn prepare(
    config: &AppConfig,
    owner: Uuid,
    provider: &str,
    saved: &ProviderConnection,
) -> Result<(Url, Request<Body>), Failure> {
    let base = endpoint(config, provider, saved)?;
    let target = if provider == "openai-compatible" {
        format!("{base}/models")
    } else {
        format!("{base}/models/{}", saved.model)
    };
    let url = Url::parse(&target).map_err(|_| Failure::Denied)?;
    let mut request = Request::get(url.path())
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .map_err(|_| Failure::Endpoint)?;
    authorize(config, owner, provider, saved, &url, &mut request)?;
    Ok((url, request))
}

fn endpoint(
    config: &AppConfig,
    provider: &str,
    saved: &ProviderConnection,
) -> Result<String, Failure> {
    let model = &saved.model;
    match (provider, saved.base_url.as_deref()) {
        ("openai-compatible", Some(base)) if config.provider_endpoints.permits(base) => {
            Ok(base.to_owned())
        }
        ("openai" | "anthropic", None) => {
            if model.is_empty()
                || matches!(model.as_str(), "." | "..")
                || !model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
            {
                return Err(Failure::Model);
            }
            let origin = if provider == "openai" {
                "https://api.openai.com"
            } else {
                "https://api.anthropic.com"
            };
            Ok(format!("{origin}/v1"))
        }
        _ => Err(Failure::Denied),
    }
}

fn authorize(
    config: &AppConfig,
    owner: Uuid,
    provider: &str,
    saved: &ProviderConnection,
    url: &Url,
    request: &mut Request<Body>,
) -> Result<(), Failure> {
    let headers = request.headers_mut();
    let host = HeaderValue::from_str(&url[Position::BeforeHost..Position::AfterPort])
        .map_err(|_| Failure::Denied)?;
    headers.insert(header::HOST, host);
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    if let Some(sealed) = &saved.sealed_key {
        if url.scheme() != "https" {
            return Err(Failure::Denied);
        }
        let key = config
            .provider_key
            .as_ref()
            .and_then(|key| {
                key.open(
                    owner,
                    provider,
                    &saved.model,
                    saved.base_url.as_deref(),
                    sealed,
                )
            })
            .ok_or(Failure::Unseal)?;
        let anthropic = provider == "anthropic";
        let mut bytes = Zeroizing::new(Vec::with_capacity(key.len() + 7));
        if !anthropic {
            bytes.extend_from_slice(b"Bearer ");
        }
        bytes.extend_from_slice(&key);
        let mut value = HeaderValue::from_bytes(&bytes).map_err(|_| Failure::Key)?;
        value.set_sensitive(true);
        if anthropic {
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
            headers.insert("x-api-key", value);
        } else {
            headers.insert(header::AUTHORIZATION, value);
        }
    } else if provider != "openai-compatible" {
        return Err(Failure::Key);
    }
    Ok(())
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Model>,
}

fn verify(provider: &str, expected: &str, body: Bytes) -> Result<(), Failure> {
    let available = if provider == "openai-compatible" {
        let list: Catalog = serde_json::from_slice(&body).map_err(|_| Failure::Endpoint)?;
        list.data.iter().any(|item| item.id == expected)
    } else {
        let model: Model = serde_json::from_slice(&body).map_err(|_| Failure::Endpoint)?;
        // Anthropic resolves aliases to dated IDs on the model-specific route.
        model.id == expected || (provider == "anthropic" && !model.id.is_empty())
    };
    available.then_some(()).ok_or(Failure::Model)
}
