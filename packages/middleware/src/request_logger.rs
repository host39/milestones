//! One structured log line per request.

use std::time::Instant;

use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;

use crate::request_id;

pub async fn request_logger(request: Request, next: Next) -> Response {
    let method = request.method().to_string();
    let route = request.extensions().get::<MatchedPath>().cloned();
    let start = Instant::now();

    let response = next.run(request).await;

    let duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let path = route.as_ref().map_or("unmatched", MatchedPath::as_str);
    let status = response.status().as_u16();
    let request_id = request_id::current();
    let request_id = request_id.as_deref();

    match status {
        413 => tracing::warn!(
            method,
            path,
            status,
            duration_ms,
            request_id,
            "middleware.http.body-too-large"
        ),
        500.. => tracing::error!(
            method,
            path,
            status,
            duration_ms,
            request_id,
            "middleware.http.failed"
        ),
        400.. => tracing::warn!(
            method,
            path,
            status,
            duration_ms,
            request_id,
            "middleware.http.client-error"
        ),
        _ => tracing::info!(
            method,
            path,
            status,
            duration_ms,
            request_id,
            "middleware.http.ok"
        ),
    }

    response
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Body;
    use axum::middleware::from_fn;
    use axum::routing::get;
    use milestones_core::DomainError;
    use tower::ServiceExt;

    use super::*;
    use crate::HttpError;

    #[derive(Default)]
    struct Logs(Mutex<Vec<u8>>);

    impl Write for &Logs {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().expect("logs").write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn logs_only_route_templates() {
        let logs = Arc::new(Logs::default());
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Arc::clone(&logs))
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let app = Router::new()
            .route("/accounts/{user}/sessions/{session}", get(|| async {}))
            .route(
                "/missing",
                get(|| async { HttpError::from(DomainError::not_found("Goal", "private-id")) }),
            )
            .route(
                "/error",
                get(|| async {
                    HttpError::from(DomainError::internal(
                        "database.goals.get.failed",
                        "private source",
                    ))
                }),
            )
            .fallback(crate::not_found)
            .layer(from_fn(request_logger));
        for uri in [
            "/accounts/private-user/sessions/private-session?private-query",
            "/unknown/private-path?private-query",
            "/missing",
            "/error",
        ] {
            let request = Request::get(uri).body(Body::empty()).expect("request");
            app.clone().oneshot(request).await.expect("response");
        }

        let bytes = logs.0.lock().expect("logs");
        let output = std::str::from_utf8(&bytes).expect("UTF-8 logs");
        assert!(output.contains("/accounts/{user}/sessions/{session}"));
        assert!(output.contains("unmatched"));
        assert!(output.contains("database.goals.get.failed"));
        assert!(!output.contains("private"));
    }
}
