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
mod tests {
    use super::*;

    use axum::Router;
    use axum::body::Body;
    use axum::http::header::{
        ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_REQUEST_HEADERS,
        ACCESS_CONTROL_REQUEST_METHOD,
    };
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use tower::ServiceExt;

    fn options(allow_localhost: bool, allowed: &[&str]) -> CorsOptions {
        CorsOptions {
            allow_localhost,
            allowed_origins: allowed
                .iter()
                .map(|entry| entry.parse().expect("valid CORS rule"))
                .collect(),
        }
    }

    #[test]
    fn rejects_noncanonical_and_ambiguous_rules() {
        for entry in [
            "null",
            "*",
            "*.example.org",
            "https://*.example.org",
            "https://EXAMPLE.org",
            "https://example.org:443",
            "https://example.org:65536",
            "https://user:pass@example.org",
            "https://example.org/",
            "https://example.org/path",
            "https://example.org?query",
            "https://example.org#fragment",
            "http://example.org",
            "example.org:8443",
            ".127.0.0.1",
        ] {
            assert!(entry.parse::<CorsOrigin>().is_err(), "{entry}");
        }
    }

    #[test]
    fn matches_canonical_origins_without_widening_exact_rules() {
        let rules = options(false, &["https://app.example.org:8443", "https://[::1]"]);
        for origin in ["https://app.example.org:8443", "https://[::1]"] {
            assert!(is_allowed(origin, &rules));
        }
        for origin in [
            "https://sibling.example.org:8443",
            "https://app.example.org",
            "https://app.example.org:8444",
            "http://app.example.org:8443",
            "https://app.example.org:08443",
            "https://APP.example.org:8443",
            "https://app.example.org:8443/",
            "https://app.example.org:8443?query",
            "https://app.example.org:8443#fragment",
            "https://user@app.example.org:8443",
            "null",
        ] {
            assert!(!is_allowed(origin, &rules), "{origin}");
        }
    }

    #[test]
    fn preserves_host_suffix_and_local_rules_for_valid_origins() {
        for origin in ["http://localhost:4000", "https://127.0.0.1:8443"] {
            assert!(is_allowed(origin, &options(true, &[])));
            assert!(!is_allowed(origin, &options(false, &[])));
        }
        let rules = options(
            false,
            &["api.example.com", ".example.org", "tauri.localhost"],
        );
        for origin in [
            "https://api.example.com",
            "http://api.example.com:8443",
            "https://app.example.org",
            "http://tauri.localhost",
        ] {
            assert!(is_allowed(origin, &rules));
        }
        for origin in [
            "https://example.org",
            "https://notexample.org",
            "https://example.org.evil.test",
            "https://api.example.com:garbage",
            "https://api.example.com/path",
            "https://local@api.example.com",
        ] {
            assert!(!is_allowed(origin, &rules), "{origin}");
        }
    }

    #[tokio::test]
    async fn only_exact_origin_receives_preflight_access_with_taskies_header() {
        let app = Router::new()
            .route("/resource", get(|| async {}))
            .layer(cors(options(false, &["https://app.example.org:8443"])));
        for (origins, allowed) in [
            (&["https://app.example.org:8443"][..], true),
            (&["https://app.example.org"][..], false),
            (&["http://app.example.org:8443"][..], false),
            (&["https://sibling.example.org:8443"][..], false),
            (
                &["https://app.example.org:8443", "https://other.test"][..],
                false,
            ),
        ] {
            let mut request = Request::builder()
                .method(Method::OPTIONS)
                .uri("/resource")
                .header(ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .header(ACCESS_CONTROL_REQUEST_HEADERS, "x-taskies-link");
            for &origin in origins {
                request = request.header(ORIGIN, origin);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).expect("request"))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK);
            let headers = response.headers();
            if allowed {
                assert_eq!(headers[ACCESS_CONTROL_ALLOW_ORIGIN], origins[0]);
                assert_eq!(headers[ACCESS_CONTROL_ALLOW_HEADERS], "x-taskies-link");
            } else {
                assert!(!headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
            }
        }
    }
}
