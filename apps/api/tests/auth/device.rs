//! Runs these tests against the records of an unlocked device instead of PostgreSQL.
//!
//! `MILESTONES_PLANNING=device` puts the planning routes on `milestones-device`; sign-in and
//! everything else stay on the server. Both must give the same answers. Requests alternate
//! between two devices that only exchange their changes, so nothing may get lost on the way.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::middleware::{from_fn, map_response};
use axum::response::Response;
use milestones_database::DbPool;
use milestones_device::{Store, planning};
use milestones_middleware::{
    CorsOptions, People, cors, deadline, method_not_allowed, request_id, security_headers,
};
use rsauth::RsAuth;
use tokio::sync::Mutex;
use tower::ServiceExt;
use uuid::Uuid;

/// Two devices with the same records, and which of them answers next.
type Devices = Arc<Mutex<([Store; 2], usize)>>;

static DEVICES: LazyLock<std::sync::Mutex<HashMap<String, Devices>>> =
    LazyLock::new(Default::default);

pub fn is_selected() -> bool {
    std::env::var("MILESTONES_PLANNING").is_ok_and(|value| value == "device")
}

/// One pair for each test database, also when a test starts the app twice.
fn devices(db: &DbPool) -> Devices {
    let options = db.connect_options();
    let name = options.get_database().unwrap_or_default().to_owned();
    DEVICES
        .lock()
        .expect("devices")
        .entry(name)
        .or_default()
        .clone()
}

struct Apps {
    db: DbPool,
    devices: Devices,
    routers: [Router; 2],
}

async fn alternate(State(apps): State<Arc<Apps>>, request: Request) -> Response {
    let mut devices = apps.devices.lock().await;
    let (stores, turn) = &mut *devices;
    let current = *turn;
    *turn = 1 - current;
    let people: Vec<(String, Uuid)> = sqlx::query_as("SELECT username, id FROM auth.users")
        .fetch_all(&apps.db)
        .await
        .unwrap_or_default();
    stores[current].set_people(people);
    let response = apps.routers[current]
        .clone()
        .oneshot(request)
        .await
        .expect("infallible");

    let changes = stores[current].pending().expect("changes");
    if !changes.is_empty() {
        stores[current].confirm();
        stores[1 - current]
            .load(
                changes
                    .iter()
                    .map(|change| (change.kind, change.id, change.content.as_deref())),
            )
            .expect("changes load");
    }
    response
}

async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

fn device(store: &Store, auth: &RsAuth, server: Router) -> Router {
    let services = planning(store, People::new(auth.service().clone()));
    let (router, _) = milestones_planning::router()
        .with_state::<()>(services)
        .split_for_parts();
    router
        .route_layer(from_fn(deadline))
        .route_layer(DefaultBodyLimit::max(64 * 1024))
        .route_layer(auth.guard())
        .route_layer(map_response(private))
        .method_not_allowed_fallback(method_not_allowed)
        .layer(from_fn(request_id))
        .layer(cors(CorsOptions {
            allow_localhost: true,
            allowed_origins: Vec::new(),
        }))
        .layer(from_fn(security_headers))
        .fallback_service(server)
}

pub fn over(db: DbPool, auth: &RsAuth, server: Router) -> Router {
    let devices = devices(&db);
    let stores = devices.try_lock().expect("idle devices").0.clone();
    let routers = stores.map(|store| device(&store, auth, server.clone()));
    let apps = Apps {
        db,
        devices,
        routers,
    };
    Router::new().fallback(alternate).with_state(Arc::new(apps))
}
