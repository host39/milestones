use std::convert::Infallible;
use std::path::PathBuf;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{ACCEPT, CACHE_CONTROL, HeaderValue, VARY};
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use milestones_core::BoxError;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

#[derive(Clone)]
struct Web {
    assets: ServeDir,
    index: ServeFile,
}

pub(crate) async fn mount(app: Router, root: PathBuf) -> Result<Router, BoxError> {
    let index = root.join("index.html");
    if !root.is_absolute() || !tokio::fs::metadata(&index).await?.is_file() {
        return Err("api.web.root.invalid".into());
    }
    let web = Web {
        assets: ServeDir::new(root).append_index_html_on_directories(false),
        index: ServeFile::new(index),
    };
    Ok(app.layer(from_fn_with_state(web, serve)))
}

async fn serve(State(web): State<Web>, request: Request, next: Next) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return next.run(request).await;
    }

    let path = request.uri().path();
    let root = path == "/";
    if path.starts_with("/static/") || matches!(path, "/favicon.svg" | "/manifest.webmanifest") {
        let immutable = hashed_asset(path);
        let mut response = respond(web.assets.oneshot(request).await);
        let status = response.status();
        let cache = if immutable && (status.is_success() || status == StatusCode::NOT_MODIFIED) {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(cache));
        return response;
    }

    let mut response = if browser_page(path) && (!root || accepts_html(&request)) {
        let mut response = respond(web.index.oneshot(request).await);
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        response
    } else {
        next.run(request).await
    };
    if root {
        response
            .headers_mut()
            .append(VARY, HeaderValue::from_static("Accept"));
    }
    response
}

fn accepts_html(request: &Request) -> bool {
    request.headers().get_all(ACCEPT).iter().any(|value| {
        value.to_str().is_ok_and(|value| {
            value.split(',').any(|media| {
                media
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/html"))
            })
        })
    })
}

fn browser_page(path: &str) -> bool {
    // The API owns every route except the SPA routes in apps/web/src/routes/index.tsx.
    let mut parts = path.trim_end_matches('/').split('/').skip(1);
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (None, None, None, None) => path == "/",
        (Some("goals" | "selection"), None, None, None) => true,
        (Some("goals" | "tasks"), Some(id), None, None) => !id.is_empty(),
        (Some("projects"), Some(project), Some(view), None) => {
            !project.is_empty() && !view.is_empty()
        }
        _ => false,
    }
}

fn hashed_asset(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .and_then(|file| file.rsplit('.').nth(1))
        .is_some_and(|hash| hash.len() == 10 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn respond<T: IntoResponse>(response: Result<T, Infallible>) -> Response {
    match response {
        Ok(response) => response.into_response(),
        Err(error) => match error {},
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE};
    use axum::http::{Method, StatusCode};
    use axum::routing::get;
    use tower::ServiceExt;
    use uuid::Uuid;

    #[tokio::test]
    async fn serves_browser_routes_and_assets_beside_the_api() {
        let root = std::env::temp_dir().join(format!("milestones-web-{}", Uuid::now_v7()));
        std::fs::create_dir_all(root.join("static")).expect("create web directory");
        std::fs::write(root.join("index.html"), "<html>Milestones</html>").expect("write index");
        std::fs::write(root.join("static/index.abcd012345.js"), "void 0").expect("write asset");
        let api = Router::new()
            .route("/", get(|| async { StatusCode::NO_CONTENT }))
            .route(
                "/health/ready",
                get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
            )
            .route(
                "/web/api/v1/projects",
                get(|| async { StatusCode::UNAUTHORIZED }),
            );
        let app = super::mount(api, root.clone()).await.expect("mount web");

        for path in [
            "/",
            "/projects/project/view",
            "/goals/id/",
            "/tasks/id",
            "/selection",
        ] {
            let response = send(&app, Method::GET, path, "text/html,application/xhtml+xml").await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert!(
                response.headers()[CONTENT_TYPE]
                    .to_str()
                    .expect("content type")
                    .starts_with("text/html")
            );
            assert_eq!(response.headers()[CACHE_CONTROL], "no-cache");
        }
        let asset = send(&app, Method::HEAD, "/static/index.abcd012345.js", "*/*").await;
        assert_eq!(asset.status(), StatusCode::OK);
        assert_eq!(
            asset.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );

        for (method, path, accept, status) in [
            (Method::GET, "/", "application/json", StatusCode::NO_CONTENT),
            (
                Method::GET,
                "/health/ready",
                "text/html",
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                Method::GET,
                "/web/api/v1/projects",
                "text/html",
                StatusCode::UNAUTHORIZED,
            ),
            (
                Method::GET,
                "/web/api/v1/missing",
                "text/html",
                StatusCode::NOT_FOUND,
            ),
            (
                Method::GET,
                "/api/v1/missing",
                "text/html",
                StatusCode::NOT_FOUND,
            ),
            (
                Method::GET,
                "/static/missing.abcd012345.js",
                "text/html",
                StatusCode::NOT_FOUND,
            ),
            (
                Method::GET,
                "/static/%2e%2e/index.html",
                "text/html",
                StatusCode::NOT_FOUND,
            ),
            (
                Method::GET,
                "/projects//view",
                "text/html",
                StatusCode::NOT_FOUND,
            ),
            (
                Method::POST,
                "/tasks/id",
                "text/html",
                StatusCode::NOT_FOUND,
            ),
        ] {
            assert_eq!(
                send(&app, method, path, accept).await.status(),
                status,
                "{path}"
            );
        }
        std::fs::remove_dir_all(root).expect("remove web directory");
    }

    async fn send(
        app: &Router,
        method: Method,
        path: &str,
        accept: &str,
    ) -> axum::response::Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(ACCEPT, accept)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response")
    }
}
