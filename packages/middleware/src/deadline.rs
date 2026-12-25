//! Request deadline: a request whose handler, including reading its body, takes longer than
//! [`REQUEST_TIMEOUT`] gets `408 Request Timeout` and its work is dropped.
//!
//! The deadline ends when the response head is ready, so a streamed response body is not cut off.
//! The server bounds the time to send headers itself (`apps/api` `helpers::serve`).

use std::time::Duration;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error_handler::HttpError;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub async fn deadline(request: Request, next: Next) -> Response {
    within(next.run(request)).await
}

/// Limit the time to prepare a response without timing the transfer itself.
pub async fn within(response: impl Future<Output = Response>) -> Response {
    match tokio::time::timeout(REQUEST_TIMEOUT, response).await {
        Ok(response) => response,
        Err(_) => HttpError::Status {
            status: StatusCode::REQUEST_TIMEOUT,
            message: "The request took too long",
            code: "REQUEST_TIMEOUT",
        }
        .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::routing::get;
    use tower::ServiceExt;

    use super::*;

    fn app() -> Router {
        Router::new()
            .route("/fast", get(|| async { "ok" }))
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(REQUEST_TIMEOUT * 2).await;
                    "late"
                }),
            )
            .layer(axum::middleware::from_fn(deadline))
    }

    async fn status(path: &str) -> StatusCode {
        let request = Request::builder()
            .uri(path)
            .body(Body::empty())
            .expect("request");
        app().oneshot(request).await.expect("response").status()
    }

    #[tokio::test(start_paused = true)]
    async fn answers_408_after_the_deadline() {
        assert_eq!(status("/slow").await, StatusCode::REQUEST_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn leaves_fast_requests_alone() {
        assert_eq!(status("/fast").await, StatusCode::OK);
    }
}
