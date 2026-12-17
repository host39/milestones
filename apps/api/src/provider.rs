//! Read-only provider probes. The HTTP exchange never sees user project data.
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
    let model = &saved.model;
    let base = saved.base_url.as_deref();
    let target = match (provider, base) {
        ("openai-compatible", Some(base)) if config.provider_endpoints.permits(base) => {
            format!("{base}/models")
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
            format!("{origin}/v1/models/{model}")
        }
        _ => return Err(Failure::Denied),
    };
    let url = Url::parse(&target).map_err(|_| Failure::Denied)?;
    let mut request = Request::get(url.path())
        .header(
            header::HOST,
            &url[Position::BeforeHost..Position::AfterPort],
        )
        .header(header::ACCEPT, "application/json")
        .header(header::CONNECTION, "close");
    if let Some(sealed) = &saved.sealed_key {
        if url.scheme() != "https" {
            return Err(Failure::Denied);
        }
        let key = config
            .provider_key
            .as_ref()
            .and_then(|key| key.open(owner, provider, model, base, sealed))
            .ok_or(Failure::Unseal)?;
        let anthropic = provider == "anthropic";
        let mut bytes = Zeroizing::new(Vec::with_capacity(key.len() + 7));
        if !anthropic {
            bytes.extend_from_slice(b"Bearer ");
        }
        bytes.extend_from_slice(&key);
        let mut value = HeaderValue::from_bytes(&bytes).map_err(|_| Failure::Key)?;
        value.set_sensitive(true);
        request = if anthropic {
            request
                .header("anthropic-version", "2023-06-01")
                .header("x-api-key", value)
        } else {
            request.header(header::AUTHORIZATION, value)
        };
    } else if provider != "openai-compatible" {
        return Err(Failure::Key);
    }
    Ok((
        url,
        request.body(Body::empty()).map_err(|_| Failure::Endpoint)?,
    ))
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
