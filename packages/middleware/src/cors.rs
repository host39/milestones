//! CORS for browser clients.

use std::str::FromStr;

use axum::http::header::{CONTENT_DISPOSITION, ETAG, LOCATION, ORIGIN};
use axum::http::{HeaderName, HeaderValue, Method};
use tower_http::cors::{AllowHeaders, AllowOrigin, CorsLayer};
use url::Url;

use crate::request_id::REQUEST_ID_HEADER;

pub const VIEW_REVISION_HEADER: HeaderName = HeaderName::from_static("x-view-revision");

#[derive(Clone, Debug, Default)]
pub struct CorsOptions {
    /// Allow requests from localhost (useful for local development).
    pub allow_localhost: bool,
    /// Exact, canonical origins as serialized by browser and Tauri clients.
    pub allowed_origins: Vec<CorsOrigin>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CorsOrigin(String);

impl FromStr for CorsOrigin {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        (value == "tauri://localhost" || canonical_origin(value).is_some())
            .then(|| Self(value.to_owned()))
            .ok_or(())
    }
}

fn canonical_origin(value: &str) -> Option<Url> {
    let origin = Url::parse(value).ok()?;
    (matches!(origin.scheme(), "http" | "https")
        && !value.contains('*')
        && origin.origin().ascii_serialization() == value)
        .then_some(origin)
}

pub fn cors(options: CorsOptions) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(
            move |origin: &HeaderValue, parts| {
                parts.headers.get_all(ORIGIN).iter().count() == 1
                    && origin
                        .to_str()
                        .is_ok_and(|value| is_allowed(value, &options))
            },
        ))
        .allow_methods([
            Method::GET,
            Method::HEAD,
            Method::PUT,
            Method::POST,
            Method::DELETE,
            Method::PATCH,
        ])
        .allow_headers(AllowHeaders::mirror_request())
        .expose_headers([
            REQUEST_ID_HEADER,
            CONTENT_DISPOSITION,
            ETAG,
            LOCATION,
            VIEW_REVISION_HEADER,
            HeaderName::from_static("upload-id"),
            HeaderName::from_static("upload-offset"),
        ])
}

fn is_allowed(value: &str, options: &CorsOptions) -> bool {
    options
        .allowed_origins
        .iter()
        .any(|origin| origin.0 == value)
        || (options.allow_localhost
            && canonical_origin(value).is_some_and(|origin| {
                origin.scheme() == "http"
                    && matches!(origin.host_str(), Some("localhost" | "127.0.0.1"))
            }))
}

#[cfg(test)]
mod tests;
