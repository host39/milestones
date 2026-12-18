//! CORS for browser clients.

use std::str::FromStr;

use axum::http::header::{CONTENT_DISPOSITION, ETAG, LOCATION, ORIGIN};
use axum::http::{HeaderName, HeaderValue, Method};
use tower_http::cors::{AllowHeaders, AllowOrigin, CorsLayer};
use url::{Host, Url};

use crate::request_id::REQUEST_ID_HEADER;

pub const VIEW_REVISION_HEADER: HeaderName = HeaderName::from_static("x-view-revision");

#[derive(Clone, Debug, Default)]
pub struct CorsOptions {
    /// Allow requests from localhost (useful for local development).
    pub allow_localhost: bool,
    /// Canonical HTTPS origins, hostnames or dot-prefixed hostname suffixes.
    pub allowed_origins: Vec<CorsOrigin>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CorsOrigin(OriginRule);

#[derive(Clone, Debug, Eq, PartialEq)]
enum OriginRule {
    Exact(String),
    Host(String),
    Suffix(String),
}

impl FromStr for CorsOrigin {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.contains("://") {
            return canonical_origin(value)
                .filter(|origin| origin.scheme() == "https")
                .map(|_| Self(OriginRule::Exact(value.to_owned())))
                .ok_or(());
        }
        if value == "null" || value.contains('*') {
            return Err(());
        }
        let hostname = value.strip_prefix('.').unwrap_or(value);
        let host = Host::parse(hostname).map_err(|_| ())?;
        if host.to_string() != hostname || hostname.starts_with('.') {
            return Err(());
        }
        if hostname == value {
            Ok(Self(OriginRule::Host(hostname.to_owned())))
        } else if matches!(host, Host::Domain(_)) {
            Ok(Self(OriginRule::Suffix(value.to_owned())))
        } else {
            Err(())
        }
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
    let Some(origin) = canonical_origin(value) else {
        return false;
    };
    let Some(host) = origin.host_str() else {
        return false;
    };
    (options.allow_localhost && matches!(host, "localhost" | "127.0.0.1"))
        || options.allowed_origins.iter().any(|rule| match &rule.0 {
            OriginRule::Exact(allowed) => value == allowed.as_str(),
            OriginRule::Host(allowed) => host == allowed.as_str(),
            OriginRule::Suffix(allowed) => host.ends_with(allowed.as_str()),
        })
}

#[cfg(test)]
mod tests;
