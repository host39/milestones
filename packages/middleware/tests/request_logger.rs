#![cfg(feature = "server")]

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::middleware::from_fn;
use axum::routing::get;
use milestones_core::DomainError;
use milestones_middleware::{HttpError, not_found, request_logger};
use tower::ServiceExt;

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
    // This integration test has its own process and tracing callsite registry.
    tracing::subscriber::set_global_default(subscriber).expect("test subscriber");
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
        .fallback(not_found)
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
    assert!(output.contains("database.goals.get.failed"), "{output}");
    assert!(!output.contains("private"));
}
