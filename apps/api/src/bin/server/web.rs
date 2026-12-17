use std::convert::Infallible;
use std::path::PathBuf;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY, VARY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use milestones_core::BoxError;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const ASSET_POLICY: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
// OPAQUE compiles its embedded WebAssembly inside a same-origin worker. The worker
// uses the policy from its own JavaScript response.
const WORKER_POLICY: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const PWA_WORKER_PATH: &str = "/pwa-worker.js";
const PWA_WORKER_POLICY: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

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
    if path.starts_with("/static/")
        || matches!(
            path,
            "/favicon.svg" | "/manifest.webmanifest" | PWA_WORKER_PATH
        )
    {
        let immutable = hashed_asset(path);
        let policy = match path {
            PWA_WORKER_PATH => PWA_WORKER_POLICY,
            _ if path.starts_with("/static/js/") && path.ends_with(".js") => WORKER_POLICY,
            _ => ASSET_POLICY,
        };
        let mut response = respond(web.assets.oneshot(request).await);
        let status = response.status();
        let cache = if immutable && (status.is_success() || status == StatusCode::NOT_MODIFIED) {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        web_headers(&mut response, cache, policy);
        return response;
    }

    let mut response = if browser_page(path) && (!root || accepts_html(&request)) {
        let mut response = respond(web.index.oneshot(request).await);
        web_headers(&mut response, "no-cache", PAGE_POLICY);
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

fn web_headers(response: &mut Response, cache: &'static str, policy: &'static str) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(policy));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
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
    use axum::http::header::{
        ACCEPT, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY,
        X_CONTENT_TYPE_OPTIONS,
    };
    use axum::http::{Method, StatusCode};
    use axum::routing::get;
    use tower::ServiceExt;
    use uuid::Uuid;

    #[tokio::test]
    async fn serves_browser_routes_and_assets_beside_the_api() {
        let root = std::env::temp_dir().join(format!("milestones-web-{}", Uuid::now_v7()));
        std::fs::create_dir_all(root.join("static/js")).expect("create web directory");
        std::fs::write(root.join("index.html"), "<html>Milestones</html>").expect("write index");
        std::fs::write(root.join("static/js/index.abcd012345.js"), "void 0").expect("write asset");
        std::fs::write(root.join("favicon.svg"), "<svg/>").expect("write favicon");
        std::fs::write(root.join("pwa-worker.js"), "void 0").expect("write service worker");
        let api = Router::new()
            .route("/", get(|| async { StatusCode::NO_CONTENT }))
            .route(
                "/ui",
                get(|| async { ([(CONTENT_SECURITY_POLICY, "default-src 'none'")], "Swagger") }),
            )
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
            let policy = web_policy(&response);
            assert!(policy.contains("script-src 'self';"));
            assert!(policy.contains("worker-src 'self';"));
            assert!(policy.contains("style-src 'self' 'unsafe-inline';"));
        }
        let asset = send(&app, Method::HEAD, "/static/js/index.abcd012345.js", "*/*").await;
        assert_eq!(asset.status(), StatusCode::OK);
        assert_eq!(
            asset.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(web_policy(&asset).contains("script-src 'self' 'wasm-unsafe-eval';"));

        let icon = send(&app, Method::GET, "/favicon.svg", "*/*").await;
        assert_eq!(icon.status(), StatusCode::OK);
        assert!(web_policy(&icon).starts_with("default-src 'none';"));
        assert!(!web_policy(&icon).contains("wasm-unsafe-eval"));

        for method in [Method::GET, Method::HEAD] {
            let worker = send(&app, method, super::PWA_WORKER_PATH, "*/*").await;
            assert_eq!(worker.status(), StatusCode::OK);
            assert!(
                worker.headers()[CONTENT_TYPE]
                    .to_str()
                    .expect("worker content type")
                    .contains("/javascript")
            );
            assert_eq!(worker.headers()[CACHE_CONTROL], "no-cache");
            assert_eq!(worker.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(web_policy(&worker), super::PWA_WORKER_POLICY);
        }

        let docs = send(&app, Method::GET, "/ui", "text/html").await;
        assert_eq!(
            docs.headers()[CONTENT_SECURITY_POLICY],
            "default-src 'none'"
        );
        assert!(!docs.headers().contains_key(REFERRER_POLICY));

        let api_root = send(&app, Method::GET, "/", "application/json").await;
        assert!(!api_root.headers().contains_key(CONTENT_SECURITY_POLICY));
        assert!(!api_root.headers().contains_key(X_CONTENT_TYPE_OPTIONS));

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

    fn web_policy(response: &axum::response::Response) -> &str {
        let headers = response.headers();
        assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[REFERRER_POLICY], "same-origin");
        let policy = headers[CONTENT_SECURITY_POLICY]
            .to_str()
            .expect("CSP value");
        assert!(policy.contains("frame-ancestors 'none'"));
        assert!(!policy.contains("'unsafe-eval'"));
        policy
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
