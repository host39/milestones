//! HTTP adapter: builds the axum app from its dependencies.
//!
//! The server gets its dependencies from [`helpers::bootstrap::ApiContext::create`].
//! Route handlers never wire services themselves.

mod account;
mod admission;
pub mod config;
pub mod helpers;
mod hosted;
mod provider;
pub mod routes;
mod sealed;
mod storage;
pub use crate::storage::LocalAttachments;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{HeaderValue, STRICT_TRANSPORT_SECURITY};
use axum::middleware::{Next, from_fn, from_fn_with_state, map_response};
use axum::response::Response;
use axum::{Extension, Router};
use milestones_core::domains::mcp::McpService;
use milestones_database::DbPool;
use milestones_database::repositories::{
    PgAuditRepository, PgChangeRepository, PgJobRepository, PgMcpRepository,
};
use milestones_middleware::{
    BrowserAuth, Connections, CorsOptions, People, browser_only_forward, browser_session,
    catch_panics, cors, method_not_allowed, not_found, request_id, request_logger,
    security_headers,
};
use rsauth::{IpRange, RsAuth};
use tokio::sync::watch;

pub use crate::config::{AppConfig, AppState};
use crate::routes::mcp::oauth;
use crate::sealed::Encryption;

#[derive(Clone, Copy)]
struct BrowserRequest;

pub struct AppDependencies {
    pub stream_shutdown: watch::Sender<bool>,
    pub config: AppConfig,
    pub db: DbPool,
    pub auth: RsAuth,
    pub attachments: Option<Arc<LocalAttachments>>,
}

pub(crate) fn operator_sealer(auth: &RsAuth) -> rsauth::Sealer {
    rsauth::sealer(
        auth.config()
            .encryption()
            .expect("Milestones requires a server encryption key"),
        "milestones",
    )
}

pub fn create_app(dependencies: AppDependencies) -> Router {
    assemble_app(dependencies).0
}

pub(crate) fn assemble_app(dependencies: AppDependencies) -> (Router, AppState) {
    let AppDependencies {
        stream_shutdown,
        config,
        db,
        auth,
        attachments,
    } = dependencies;
    let cors_options = CorsOptions {
        allow_localhost: config.environment.is_local(),
        allowed_origins: config.cors_allowed_origins.clone(),
    };
    let encryption = Arc::new(Encryption::new(
        &db,
        &auth,
        config.attachment_owner_max_bytes,
        config.sealed_owner_max_bytes,
    ));
    let mcp = Arc::new(routes::mcp::Mcp::new(
        McpService::new(Arc::new(PgMcpRepository::new(
            db.clone(),
            operator_sealer(&auth),
        ))),
        &auth,
    ));
    let state = AppState {
        encryption: Arc::clone(&encryption),
        hosted: Arc::new(hosted::Hosted::new(&auth)),
        attachments,
        audit: PgAuditRepository::new(db.clone(), operator_sealer(&auth)),
        jobs: PgJobRepository::new(db.clone()),
        provider_slots: Arc::new(admission::Queue::new(8, "PROVIDER_BUSY")),
        config: Arc::new(config),
        mcp,
        changes: Arc::new(PgChangeRepository::new(db.clone())),
        people: People::new(auth.service().clone()),
        db,
    };

    let (router, openapi) = routes::router(&auth, stream_shutdown).split_for_parts();
    #[cfg(feature = "docs")]
    let router = if state.config.environment.is_local() {
        let mut openapi = openapi;
        openapi.paths.paths.retain(|path, _| {
            !milestones_middleware::forward_auth_path(path)
                && !matches!(
                    path.as_str(),
                    "/api/auth/sharing/changes" | "/api/auth/sharing/invitations"
                )
        });
        router.merge(
            routes::docs::router(openapi).route_layer(from_fn(milestones_middleware::deadline)),
        )
    } else {
        router
    };
    #[cfg(not(feature = "docs"))]
    drop(openapi);

    let router = router
        .method_not_allowed_fallback(method_not_allowed)
        .layer(from_fn_with_state(
            (Arc::clone(&encryption), Arc::clone(auth.service())),
            sealed::guard_provider_writes,
        ))
        .layer(from_fn_with_state(account::service(&auth), account::guard));

    // Share the provider, rate limits and guarded handlers. Only native routes use CORS.
    let web = state.config.web_origin.clone().map(|origin| {
        router
            .clone()
            .fallback(not_found)
            .layer(Extension(BrowserRequest))
            .layer(from_fn_with_state(
                BrowserAuth::new(origin, &auth),
                browser_session,
            ))
    });
    let device_passwords = account::device_passwords(router.clone().with_state(state.clone()));
    let mut app = logged(
        router
            .merge(device_passwords)
            .fallback(not_found)
            .layer(from_fn(browser_only_forward)),
    )
    .layer(cors(cors_options));
    if let Some(web) = web {
        app = app.nest("/web", logged(web));
    }
    if auth.access_tokens().is_some() {
        let mut mcp = routes::mcp::router(&auth);
        let web_origin = state.config.web_origin.clone();
        if let Some(connections) = web_origin.and_then(|origin| Connections::new(origin, &auth)) {
            let challenge = oauth::challenge(connections.origin());
            mcp = mcp
                .layer(map_response(move |response| {
                    std::future::ready(oauth::with_challenge(&challenge, response))
                }))
                .merge(oauth::router(connections));
        }
        app = app.merge(logged(mcp));
    }
    let trusted_proxies: Arc<[IpRange]> = auth.config().trusted_proxies().into();
    let app = app
        .with_state(state.clone())
        .layer(from_fn_with_state(trusted_proxies, warn_untrusted_proxy))
        .layer(from_fn(security_headers));
    (app, state)
}

async fn warn_untrusted_proxy(
    State(proxies): State<Arc<[IpRange]>>,
    request: Request,
    next: Next,
) -> Response {
    static WARNED: AtomicBool = AtomicBool::new(false);

    if request.headers().contains_key("x-forwarded-for")
        && let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>()
        && !proxies
            .iter()
            .any(|range| range.contains(peer.ip().to_canonical()))
        && !WARNED.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(peer = %peer.ip(), "api.proxy.forwarded-for.untrusted");
    }

    next.run(request).await
}

/// Send a browser policy when the response is served through the HTTPS reverse proxy.
pub async fn transport_security(mut response: Response) -> Response {
    response.headers_mut().insert(
        STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static("max-age=31536000"),
    );
    response
}

fn logged(router: Router<AppState>) -> Router<AppState> {
    router
        .layer(catch_panics())
        .layer(from_fn(request_logger))
        .layer(from_fn(request_id))
}
