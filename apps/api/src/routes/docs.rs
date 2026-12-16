//! OpenAPI document (`/doc`) and Swagger UI (`/ui`). See `docs/openapi.md`.

use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use milestones_contracts::ErrorResponse;
use utoipa::OpenApi;
use utoipa::openapi::OpenApi as OpenApiDocument;
use utoipa_swagger_ui::{Config, serve};

use crate::config::AppState;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Milestones API",
        version = "0.0.0",
        description = "HTTP API built from the Milestones starter."
    ),
    tags((name = "health", description = "Liveness and readiness checks")),
    components(schemas(ErrorResponse))
)]
pub struct ApiDoc;

const UI_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const SWAGGER_UI: &str = r##"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>Milestones API</title>
    <link rel="stylesheet" href="/ui/swagger-ui.css" />
    <link rel="license" href="/ui/swagger-ui-bundle.js.LICENSE.txt" />
    <link rel="icon" href="data:," />
  </head>
  <body>
    <div id="swagger-ui"></div>
    <script src="/ui/swagger-ui-bundle.js" defer></script>
    <script src="/ui/init.js" defer></script>
  </body>
</html>
"##;

async fn ui_asset(Path(asset): Path<String>) -> Response {
    match asset.as_str() {
        "init.js" => (
            [(CONTENT_TYPE, "text/javascript")],
            include_str!("swagger-init.js"),
        )
            .into_response(),
        "swagger-ui-bundle.js.LICENSE.txt" => {
            include_str!("swagger-ui-bundle.js.LICENSE.txt").into_response()
        }
        "swagger-ui.css" | "swagger-ui-bundle.js" => {
            match serve(&asset, Arc::new(Config::default())) {
                Ok(Some(file)) => ([(CONTENT_TYPE, file.content_type)], file.bytes).into_response(),
                _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn router(openapi: OpenApiDocument) -> Router<AppState> {
    let openapi = Arc::new(openapi);
    Router::new()
        .route(
            "/doc",
            get(move || {
                let openapi = Arc::clone(&openapi);
                async move { Json(openapi) }
            }),
        )
        .route(
            "/ui",
            get(|| async { ([(CONTENT_SECURITY_POLICY, UI_CSP)], Html(SWAGGER_UI)) }),
        )
        .route("/ui/{asset}", get(ui_asset))
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use crate::helpers::testing::{app, get};

    #[tokio::test]
    async fn serves_the_openapi_document() {
        let response = get(app().await, "/doc").await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.body["info"]["title"], "Milestones API");
        assert_eq!(
            response.body["info"]["license"]["name"],
            "PolyForm-Noncommercial-1.0.0"
        );
        assert!(response.body["paths"]["/health/ready"].is_object());
        assert!(response.body["components"]["schemas"]["ErrorResponse"].is_object());
    }

    #[tokio::test]
    async fn serves_swagger_ui_with_only_local_assets() {
        let app = app().await;
        for (path, mime, expected) in [
            ("/ui", "text/html", "src=\"/ui/swagger-ui-bundle.js\""),
            ("/ui/swagger-ui.css", "text/css", ".swagger-ui"),
            ("/ui/swagger-ui-bundle.js", "javascript", "SwaggerUIBundle"),
            ("/ui/init.js", "text/javascript", "validatorUrl: null"),
            (
                "/ui/swagger-ui-bundle.js.LICENSE.txt",
                "text/plain",
                "Apache License",
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert!(
                response.headers()[CONTENT_TYPE]
                    .to_str()
                    .expect("content type")
                    .contains(mime),
                "{path}"
            );
            if path == "/ui" {
                let csp = response.headers()[CONTENT_SECURITY_POLICY]
                    .to_str()
                    .expect("CSP");
                for directive in [
                    "default-src 'none'",
                    "script-src 'self'",
                    "connect-src 'self'",
                ] {
                    assert!(
                        csp.split("; ").any(|entry| entry == directive),
                        "{directive}"
                    );
                }
            }
            let bytes = response
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes();
            let body = std::str::from_utf8(&bytes).expect("text asset");
            assert!(body.contains(expected), "{path}");
            if path == "/ui" || path == "/ui/init.js" {
                assert!(
                    !body.contains("https://") && !body.contains("http://"),
                    "{path}"
                );
            }
            if path == "/ui/init.js" {
                assert!(body.contains("url: \"/doc\""), "{path}");
            }
        }
    }
}
