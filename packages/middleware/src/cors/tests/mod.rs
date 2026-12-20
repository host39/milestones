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
        "example.org",
        ".example.org",
        "tauri://localhost.evil.test",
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
fn permits_only_local_http_and_explicit_native_origins() {
    for origin in ["http://localhost:4000", "http://127.0.0.1:8443"] {
        assert!(is_allowed(origin, &options(true, &[])));
        assert!(!is_allowed(origin, &options(false, &[])));
    }
    let rules = options(
        false,
        &[
            "https://api.example.com",
            "tauri://localhost",
            "http://tauri.localhost",
        ],
    );
    for origin in [
        "https://api.example.com",
        "tauri://localhost",
        "http://tauri.localhost",
    ] {
        assert!(is_allowed(origin, &rules));
    }
    for origin in [
        "https://example.org",
        "https://app.example.org",
        "http://api.example.com:8443",
        "tauri://localhost:80",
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
