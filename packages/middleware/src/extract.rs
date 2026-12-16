//! Request extractors that fail with the shared error body instead of axum's plain text.

use std::fmt;
use std::marker::PhantomData;

use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use milestones_core::DomainError;
use serde::de::{DeserializeOwned, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer};

use crate::error_handler::HttpError;

/// JSON request body. Use instead of `axum::Json` in handlers so malformed bodies get a `400`
/// with `code: VALIDATION_ERROR`, oversized bodies a `413`, and a missing content type a `415`.
#[derive(Clone, Copy, Debug, Default)]
pub struct JsonBody<T>(pub T);

// Serde also accepts a positional array for named structs. Require an object and
// forward the map directly so the DTO can reject duplicate keys.
struct Object<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
    type Value = JsonBody<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(JsonBody)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for JsonBody<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(Object(PhantomData))
    }
}

impl<S, T> FromRequest<S> for JsonBody<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = HttpError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        match axum::Json::<Self>::from_request(request, state).await {
            Ok(axum::Json(value)) => Ok(value),
            Err(rejection) => Err(reject(&rejection)),
        }
    }
}

fn reject(rejection: &JsonRejection) -> HttpError {
    match rejection.status() {
        StatusCode::PAYLOAD_TOO_LARGE => HttpError::Status {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "Request body is too large.",
            code: "PAYLOAD_TOO_LARGE",
        },
        StatusCode::UNSUPPORTED_MEDIA_TYPE => HttpError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            message: "Request body must be JSON (Content-Type: application/json).",
            code: "UNSUPPORTED_MEDIA_TYPE",
        },
        _ => HttpError::Domain(DomainError::validation("Invalid JSON request body.")),
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::routing::post;
    use http_body_util::BodyExt;
    use serde::Deserialize;
    use tower::ServiceExt;

    use super::*;

    #[derive(Deserialize)]
    struct Input {
        title: String,
    }

    async fn send(content_type: &str, body: &'static str) -> (StatusCode, serde_json::Value) {
        let app = Router::new().route(
            "/",
            post(|JsonBody(input): JsonBody<Input>| async move { input.title }),
        );
        let request = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", content_type)
            .body(Body::from(body))
            .expect("request");
        let response = app.oneshot(request).await.expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    #[tokio::test]
    async fn accepts_valid_json() {
        let (status, _) = send("application/json", r#"{"title":"Hello"}"#).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn rejects_missing_fields_as_validation_errors() {
        let (status, body) = send("application/json", "{}").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "VALIDATION_ERROR");
    }

    #[tokio::test]
    async fn rejects_arrays_and_does_not_echo_parse_errors() {
        for input in [r#"["private"]"#, r#"{"title":{"private":true}}"#] {
            let (status, body) = send("application/json", input).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(body["error"], "Invalid JSON request body.");
        }
    }

    #[tokio::test]
    async fn rejects_other_content_types() {
        let (status, body) = send("text/plain", "{}").await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(body["code"], "UNSUPPORTED_MEDIA_TYPE");
    }
}
