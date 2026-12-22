//! A handler that panics answers the shared `500` body and logs its message like any other internal
//! error. Without this layer the connection closes with no response and no request log line.

use std::any::Any;

use axum::response::{IntoResponse, Response};
use milestones_core::DomainError;
use tower_http::catch_panic::CatchPanicLayer;

use crate::error_handler::HttpError;

type PanicHandler = fn(Box<dyn Any + Send>) -> Response;

pub fn catch_panics() -> CatchPanicLayer<PanicHandler> {
    CatchPanicLayer::custom(respond as PanicHandler)
}

fn respond(panic: Box<dyn Any + Send>) -> Response {
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic");
    HttpError::Domain(DomainError::internal(
        "middleware.handler.panicked",
        message,
    ))
    .into_response()
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::StatusCode;
    use axum::routing::get;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    async fn broken() {
        panic!("secret detail");
    }

    #[tokio::test]
    async fn answers_500_without_the_panic_message() {
        let app = Router::new().route("/", get(broken)).layer(catch_panics());
        let response = app
            .oneshot(Request::new(Body::empty()))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(
            body,
            serde_json::json!({ "error": "An unexpected error occurred", "code": "INTERNAL_ERROR" })
        );
    }
}
