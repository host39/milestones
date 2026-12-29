//! HTTP adapter: builds the axum app from its dependencies.
//!
//! The server gets its dependencies from [`helpers::bootstrap::ApiContext::create`].
//! Route handlers never wire services themselves.

mod account;
mod admission;
pub mod config;
pub mod helpers;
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
use milestones_core::{
    DependencyService, FieldService, GoalService, LabelService, ProjectService, SearchService,
    SharingService, StatusUpdateService, ViewService, WorkService,
};
use milestones_database::DbPool;
use milestones_database::repositories::{
    PgAssistantReplies, PgAuditRepository, PgChangeRepository, PgDependencyRepository,
    PgFieldRepository, PgGoalRepository, PgJobRepository, PgLabelRepository, PgMcpRepository,
    PgNotificationRepository, PgProjectRepository, PgSearchRepository, PgShareRepository,
    PgStatusUpdateRepository, PgTaskiesPull, PgViewRepository, PgWorkRepository,
};
use milestones_middleware::{
    BrowserAuth, Connections, CorsOptions, People, browser_only_forward, browser_session,
    catch_panics, cors, method_not_allowed, not_found, request_id, request_logger,
    security_headers,
};
use milestones_planning::Planning;
use milestones_planning::attachments::Attachments;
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

pub fn create_app(dependencies: AppDependencies) -> Router {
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
    let planning = planning(&config, &db, &auth, attachments.as_ref());
    let encryption = Arc::new(Encryption::new(
        &db,
        &auth,
        config.attachment_owner_max_bytes,
        config.sealed_owner_max_bytes,
    ));
    let backups = attachments
        .clone()
        .map(|storage| crate::storage::backups::Exporter::new(storage, db.clone()));
    let mcp = Arc::new(routes::mcp::Mcp::new(
        McpService::new(Arc::new(PgMcpRepository::new(db.clone()))),
        Arc::clone(&encryption),
        tools(&config, &planning, attachments.as_ref(), backups.clone()),
        &auth,
    ));
    let state = AppState {
        encryption: Arc::clone(&encryption),
        backups,
        attachments,
        audit: PgAuditRepository::new(db.clone()),
        jobs: PgJobRepository::new(db.clone()),
        provider_slots: Arc::new(admission::Queue::new(8, "PROVIDER_BUSY")),
        config: Arc::new(config),
        mcp,
        planning: planning.clone(),
        taskies: Arc::new(PgTaskiesPull::new(db.clone())),
        db,
    };

    let (router, openapi) = routes::router(
        &auth,
        planning,
        encryption,
        stream_shutdown,
        state.db.options().get_max_connections(),
    )
    .split_for_parts();
    #[cfg(feature = "docs")]
    let router = if state.config.environment.is_local() {
        let mut openapi = openapi;
        openapi
            .paths
            .paths
            .retain(|path, _| !milestones_middleware::forward_auth_path(path));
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
            account::Changes::new(&auth, Arc::clone(&state.encryption), state.db.clone()),
            account::guard,
        ));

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
    app.with_state(state)
        .layer(from_fn_with_state(trusted_proxies, warn_untrusted_proxy))
        .layer(from_fn(security_headers))
}

/// The services behind the planning routes, on the database.
fn planning(
    config: &AppConfig,
    db: &DbPool,
    auth: &RsAuth,
    attachments: Option<&Arc<LocalAttachments>>,
) -> Planning {
    let goals = Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
        db.clone(),
    ))));
    Planning {
        assistant_replies: Arc::new(PgAssistantReplies::new(db.clone())),
        attachments: attachments.map(|storage| Attachments {
            service: Arc::new(storage.metadata(config.attachment_owner_max_bytes)),
            files: storage.clone(),
        }),
        changes: Arc::new(PgChangeRepository::new(db.clone())),
        dependencies: Arc::new(DependencyService::new(Arc::new(
            PgDependencyRepository::new(db.clone()),
        ))),
        fields: Arc::new(FieldService::new(Arc::new(PgFieldRepository::new(
            db.clone(),
        )))),
        labels: Arc::new(LabelService::new(Arc::new(PgLabelRepository::new(
            db.clone(),
        )))),
        notifications: Arc::new(PgNotificationRepository::new(db.clone())),
        people: People::new(auth.service().clone()),
        projects: Arc::new(ProjectService::new(
            Arc::new(PgProjectRepository::new(db.clone())),
            Arc::clone(&goals),
        )),
        goals,
        search: Arc::new(SearchService::new(Arc::new(PgSearchRepository::new(
            db.clone(),
        )))),
        sharing: Arc::new(SharingService::new(Arc::new(PgShareRepository::new(
            db.clone(),
        )))),
        status_updates: Arc::new(StatusUpdateService::new(Arc::new(
            PgStatusUpdateRepository::new(db.clone()),
        ))),
        taskies: Arc::new(PgTaskiesPull::new(db.clone())),
        views: Arc::new(ViewService::new(Arc::new(PgViewRepository::new(
            db.clone(),
        )))),
        work: Arc::new(WorkService::new(Arc::new(PgWorkRepository::new(
            db.clone(),
        )))),
    }
}

/// The same services for the tools of AI apps.
fn tools(
    config: &AppConfig,
    planning: &Planning,
    attachments: Option<&Arc<LocalAttachments>>,
    backups: Option<crate::storage::backups::Exporter>,
) -> milestones_tools::Services {
    milestones_tools::Services {
        sharing: Arc::clone(&planning.sharing),
        people: Arc::new(planning.people.clone()),
        projects: Arc::clone(&planning.projects),
        goals: Arc::clone(&planning.goals),
        work: Arc::clone(&planning.work),
        dependencies: Arc::clone(&planning.dependencies),
        fields: Arc::clone(&planning.fields),
        views: Arc::clone(&planning.views),
        labels: Arc::clone(&planning.labels),
        search: Arc::clone(&planning.search),
        attachments: planning
            .attachments
            .as_ref()
            .map(|files| Arc::clone(&files.service)),
        files: attachments.map(|storage| {
            Arc::new(routes::mcp::AttachedFiles {
                storage: Arc::clone(storage),
                metadata: storage.metadata(config.attachment_owner_max_bytes),
                max_bytes: config.attachment_max_bytes,
                owner_max_bytes: config.attachment_owner_max_bytes,
            }) as Arc<dyn milestones_tools::Files>
        }),
        taskies: Arc::clone(&planning.taskies),
        backups: backups.map(|exporter| Arc::new(exporter) as Arc<dyn milestones_tools::Backups>),
    }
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
