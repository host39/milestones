//! Security headers for every response. A handler that sets one of them, such as the Swagger UI
//! page with its own content security policy, keeps its value.

use axum::extract::Request;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY, STRICT_TRANSPORT_SECURITY,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/// The API answers JSON, so nothing it sends needs to load, run, or be framed. Browsers ignore
/// `Strict-Transport-Security` over plain HTTP, so local development is unaffected.
const DEFAULTS: [(HeaderName, &str); 6] = [
    (
        CONTENT_SECURITY_POLICY,
        "default-src 'none'; frame-ancestors 'none'",
    ),
    (X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (X_FRAME_OPTIONS, "DENY"),
    (REFERRER_POLICY, "no-referrer"),
    (CACHE_CONTROL, "no-store"),
    (STRICT_TRANSPORT_SECURITY, "max-age=31536000"),
];

pub async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in DEFAULTS {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::routing::get;
    use tower::ServiceExt;

    use super::*;

    async fn headers(uri: &str) -> axum::http::HeaderMap {
        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .route(
                "/page",
                get(|| async { ([(CONTENT_SECURITY_POLICY, "default-src 'self'")], "page") }),
            )
            .layer(axum::middleware::from_fn(security_headers));
        let request = Request::builder()
            .uri(uri)
            .body(Body::empty())
            .expect("request");
        app.oneshot(request)
            .await
            .expect("response")
            .headers()
            .clone()
    }

    #[tokio::test]
    async fn sets_every_default() {
        let headers = headers("/").await;
        for (name, value) in DEFAULTS {
            assert_eq!(headers[name], value);
        }
    }

    #[tokio::test]
    async fn keeps_a_value_the_handler_set() {
        let headers = headers("/page").await;
        assert_eq!(headers[CONTENT_SECURITY_POLICY], "default-src 'self'");
        assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}
