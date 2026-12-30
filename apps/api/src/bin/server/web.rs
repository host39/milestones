use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY, VARY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state, map_response};
use axum::response::{Html, IntoResponse, Response};
use axum::{Json, Router};
use milestones_core::BoxError;
use milestones_middleware::deadline::within;
use serde::Serialize;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};
use url::Url;

const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const ASSET_POLICY: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
// OPAQUE compiles its embedded WebAssembly inside a same-origin worker. The worker
// uses the policy from its own JavaScript response.
const WORKER_POLICY: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
// Match the hosted build's meta CSP without weakening the native wrapper's static policy.
const BUNDLE_CONNECT: &str = "connect-src 'self' ipc: http://ipc.localhost;";
const HABITS_CONNECTION_PATH: &str = "/habits-connection.json";
const PWA_WORKER_PATH: &str = "/pwa-worker.js";
const PWA_WORKER_POLICY: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Habits {
    api_origin: String,
    web_origin: String,
}

impl Habits {
    pub(crate) fn from_env() -> Result<Option<Self>, BoxError> {
        Self::parse(
            std::env::var("HABITS_API_ORIGIN").ok().as_deref(),
            std::env::var("HABITS_WEB_ORIGIN").ok().as_deref(),
        )
    }

    fn parse(api: Option<&str>, web: Option<&str>) -> Result<Option<Self>, BoxError> {
        let api = api.filter(|value| !value.is_empty());
        let web = web.filter(|value| !value.is_empty());
        let Some(api) = api else {
            if web.is_some() {
                return Err("api.web.habits.api-origin.required".into());
            }
            return Ok(None);
        };
        Ok(Some(Self {
            api_origin: https_origin(api, "api.web.habits.api-origin.invalid")?,
            web_origin: https_origin(web.unwrap_or(api), "api.web.habits.web-origin.invalid")?,
        }))
    }
}

fn https_origin(value: &str, error: &'static str) -> Result<String, BoxError> {
    // Limit the alphabet before interpolating an origin into a CSP source list.
    if value.len() > 255
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":./-[]".contains(&byte))
    {
        return Err(error.into());
    }
    let url = Url::parse(value).map_err(|_| error)?;
    if url.scheme() != "https" || url.origin().ascii_serialization() != value {
        return Err(error.into());
    }
    Ok(value.to_owned())
}

#[derive(Clone)]
struct Web {
    assets: ServeDir,
    index: ServeFile,
    habits_page: Option<PeerPage>,
    oidc_page: Option<PeerPage>,
    habits: Option<Habits>,
}

#[derive(Clone)]
struct PeerPage {
    policy: HeaderValue,
    html: Arc<str>,
}

impl PeerPage {
    async fn load(index: &Path, origin: &str) -> Result<Self, BoxError> {
        let html = tokio::fs::read_to_string(index).await?;
        if html.matches(BUNDLE_CONNECT).count() != 1 {
            return Err("api.web.bundle-policy.invalid".into());
        }
        let policy = PAGE_POLICY.replace(
            "connect-src 'self';",
            &format!("connect-src 'self' {origin};"),
        );
        let bundle = format!("connect-src 'self' ipc: http://ipc.localhost {origin};");
        Ok(Self {
            policy: HeaderValue::from_str(&policy)?,
            html: Arc::from(html.replace(BUNDLE_CONNECT, &bundle)),
        })
    }
}

pub(crate) async fn mount(
    app: Router,
    root: PathBuf,
    habits: Option<Habits>,
    oidc_issuer: Option<&str>,
) -> Result<Router, BoxError> {
    let index = root.join("index.html");
    if !root.is_absolute() || !tokio::fs::metadata(&index).await?.is_file() {
        return Err("api.web.root.invalid".into());
    }
    let habits_page = match &habits {
        Some(config) => Some(PeerPage::load(&index, &config.api_origin).await?),
        None => None,
    };
    let oidc_page = match oidc_issuer {
        Some(issuer) => {
            let message = "api.web.oidc.issuer.invalid";
            let issuer = Url::parse(issuer).map_err(|_| message)?;
            let origin = https_origin(&issuer.origin().ascii_serialization(), message)?;
            Some(PeerPage::load(&index, &origin).await?)
        }
        None => None,
    };
    let web = Web {
        assets: ServeDir::new(root)
            .append_index_html_on_directories(false)
            .precompressed_gzip(),
        index: ServeFile::new(index),
        habits_page,
        oidc_page,
        habits,
    };
    Ok(app
        .layer(from_fn_with_state(web, serve))
        .layer(map_response(milestones_api::transport_security)))
}

async fn serve(State(web): State<Web>, request: Request, next: Next) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return next.run(request).await;
    }

    let path = request.uri().path();
    let root = path == "/";
    if path == HABITS_CONNECTION_PATH {
        let mut response = match web.habits {
            Some(config) if request.method() == Method::GET => Json(config).into_response(),
            Some(_) => StatusCode::OK.into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        };
        web_headers(
            &mut response,
            "no-store",
            HeaderValue::from_static(ASSET_POLICY),
        );
        return response;
    }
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
        let mut response = within(async { respond(web.assets.oneshot(request).await) }).await;
        let status = response.status();
        let cache = if immutable && (status.is_success() || status == StatusCode::NOT_MODIFIED) {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        web_headers(&mut response, cache, HeaderValue::from_static(policy));
        return response;
    }

    let recovery = matches!(path, "/auth/recover" | "/auth/enroll");
    let mut response = if recovery || (path == "/auth/android/callback" && web.oidc_page.is_some())
    {
        let mut page = serve_page(&web, None, request, "no-store").await;
        page.headers_mut()
            .insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        page
    } else if matches!(path, "/auth/oidc" | "/auth/callback") && web.oidc_page.is_some() {
        let mut page = serve_page(&web, web.oidc_page.as_ref(), request, "no-store").await;
        page.headers_mut()
            .insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        page
    } else if browser_page(path) && (!root || accepts_html(&request)) {
        serve_page(&web, web.habits_page.as_ref(), request, "no-cache").await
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

async fn serve_page(
    web: &Web,
    peer: Option<&PeerPage>,
    request: Request,
    cache: &'static str,
) -> Response {
    let (mut response, policy) = match peer {
        Some(page) => {
            let response = if request.method() == Method::HEAD {
                Html("").into_response()
            } else {
                Html(page.html.to_string()).into_response()
            };
            (response, page.policy.clone())
        }
        None => {
            let response =
                within(async { respond(web.index.clone().oneshot(request).await) }).await;
            (response, HeaderValue::from_static(PAGE_POLICY))
        }
    };
    web_headers(&mut response, cache, policy);
    response
}

fn web_headers(response: &mut Response, cache: &'static str, policy: HeaderValue) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(CONTENT_SECURITY_POLICY, policy);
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

    #[test]
    fn rejects_invalid_habits_sources() {
        for invalid in [
            "http://habits.example.com",
            "https://*.example.com",
            "https://habits.example.com;",
            "https://habits.example.com/",
            "https://habits.example.com/other",
            "https://example.com@habits.example.com",
        ] {
            assert!(
                super::Habits::parse(Some(invalid), None).is_err(),
                "{invalid}"
            );
        }
        assert!(super::Habits::parse(None, Some("https://habits.example.com")).is_err());
    }

    #[tokio::test]
    async fn allows_only_the_configured_habits_api_in_web_pages() {
        let root = std::env::temp_dir().join(format!("milestones-habits-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&root).expect("create web directory");
        std::fs::write(
            root.join("index.html"),
            format!(
                "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
                super::BUNDLE_CONNECT
            ),
        )
        .expect("write index");
        let habits = super::Habits::parse(
            Some("https://api.habits.example.com"),
            Some("https://habits.example.com"),
        )
        .expect("valid Habits origins");
        let app = super::mount(
            Router::new(),
            root.clone(),
            habits,
            Some("https://auth.example.com/oidc"),
        )
        .await
        .expect("mount web");
        let page = send(&app, Method::GET, "/", "text/html").await;
        let policy = web_policy(&page, "same-origin");
        assert!(policy.contains("connect-src 'self' https://api.habits.example.com;"));
        assert!(!policy.contains("https://auth.example.com"));
        let html = axum::body::to_bytes(page.into_body(), 4096)
            .await
            .expect("HTML");
        assert!(std::str::from_utf8(&html).expect("UTF-8").contains(
            "connect-src 'self' ipc: http://ipc.localhost https://api.habits.example.com;"
        ));
        let response = send(&app, Method::GET, super::HABITS_CONNECTION_PATH, "*/*").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("JSON");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("config");
        assert_eq!(json["apiOrigin"], "https://api.habits.example.com");
        assert_eq!(json["webOrigin"], "https://habits.example.com");

        for path in ["/auth/oidc", "/auth/callback?code=temporary-code"] {
            let page = send(&app, Method::GET, path, "text/html").await;
            assert_eq!(page.status(), StatusCode::OK);
            assert_eq!(page.headers()[CACHE_CONTROL], "no-store");
            let policy = web_policy(&page, "no-referrer");
            assert!(policy.contains("connect-src 'self' https://auth.example.com;"));
            assert!(!policy.contains("https://api.habits.example.com"));
            let html = axum::body::to_bytes(page.into_body(), 4096)
                .await
                .expect("OIDC HTML");
            assert!(std::str::from_utf8(&html).expect("UTF-8").contains(
                "connect-src 'self' ipc: http://ipc.localhost https://auth.example.com;"
            ));
        }
        let relay = send(
            &app,
            Method::GET,
            "/auth/android/callback?code=temporary-code",
            "text/html",
        )
        .await;
        assert_eq!(relay.status(), StatusCode::OK);
        assert_eq!(relay.headers()[CACHE_CONTROL], "no-store");
        assert!(web_policy(&relay, "no-referrer").contains("connect-src 'self';"));
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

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
        let app = super::mount(api, root.clone(), None, None)
            .await
            .expect("mount web");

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
            let policy = web_policy(&response, "same-origin");
            assert!(policy.contains("script-src 'self';"));
            assert!(policy.contains("worker-src 'self';"));
            assert!(policy.contains("style-src 'self' 'unsafe-inline';"));
        }
        for path in ["/auth/recover", "/auth/enroll"] {
            for method in [Method::GET, Method::HEAD] {
                let page = send(&app, method, path, "text/html").await;
                assert_eq!(page.status(), StatusCode::OK, "{path}");
                assert_eq!(page.headers()[CACHE_CONTROL], "no-store");
                web_policy(&page, "no-referrer");
            }
        }
        let disabled = send(&app, Method::GET, super::HABITS_CONNECTION_PATH, "*/*").await;
        assert_eq!(disabled.status(), StatusCode::NOT_FOUND);
        for path in ["/auth/callback", "/auth/android/callback"] {
            let callback = send(&app, Method::GET, path, "text/html").await;
            assert_eq!(callback.status(), StatusCode::NOT_FOUND);
        }
        let asset = send(&app, Method::HEAD, "/static/js/index.abcd012345.js", "*/*").await;
        assert_eq!(asset.status(), StatusCode::OK);
        assert_eq!(
            asset.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(
            web_policy(&asset, "same-origin").contains("script-src 'self' 'wasm-unsafe-eval';")
        );

        let icon = send(&app, Method::GET, "/favicon.svg", "*/*").await;
        assert_eq!(icon.status(), StatusCode::OK);
        let policy = web_policy(&icon, "same-origin");
        assert!(policy.starts_with("default-src 'none';"));
        assert!(!policy.contains("wasm-unsafe-eval"));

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
            assert_eq!(web_policy(&worker, "same-origin"), super::PWA_WORKER_POLICY);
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

    fn web_policy<'a>(response: &'a axum::response::Response, referrer_policy: &str) -> &'a str {
        let headers = response.headers();
        assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[REFERRER_POLICY], referrer_policy);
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
