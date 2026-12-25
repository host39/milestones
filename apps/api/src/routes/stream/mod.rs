use std::convert::Infallible;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{Extension, Json};
use futures_util::stream::{self, Stream};
use milestones_contracts::{ChangesDto, DetailsResponse, ErrorResponse};
use milestones_core::ChangeRepository;
use milestones_middleware::{Caller, HttpError, StreamVerifier};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use milestones_planning::changes;

#[cfg(test)]
mod tests;

const LIFETIME: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_secs(3);
const SERVER_LIMIT: usize = 64;
const OWNER_LIMIT: usize = 4;

#[derive(Clone)]
struct Streams {
    verifier: StreamVerifier,
    shutdown: watch::Sender<bool>,
    active: Arc<Mutex<Vec<Uuid>>>,
}

pub(super) fn router(
    verifier: StreamVerifier,
    shutdown: watch::Sender<bool>,
) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(cursor))
        .routes(routes!(subscribe))
        .route_layer(Extension(Streams {
            verifier,
            shutdown,
            active: Arc::default(),
        }))
}

/// The current account and share revision cursor.
#[utoipa::path(
    get, path = "/api/v1/changes", tag = "changes", operation_id = "getChanges",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, body = DetailsResponse<ChangesDto>),
        (status = 400, description = "Unexpected query parameters", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse)
    )
)]
async fn cursor(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<ChangesDto>>, HttpError> {
    changes::validate(query)?;
    let cursor = state.changes.cursor(caller.user_id).await?.to_string();
    Ok(Json(DetailsResponse {
        data: ChangesDto { cursor },
    }))
}

// The bounded list is shared by native and browser mounts. Never hold the
// mutex across an await. Dropping the worker releases both limits at once.
struct Slot {
    active: Arc<Mutex<Vec<Uuid>>>,
    owner: Uuid,
}

impl Slot {
    fn acquire(active: &Arc<Mutex<Vec<Uuid>>>, owner: Uuid) -> Result<Self, HttpError> {
        let mut owners = active.lock().unwrap_or_else(PoisonError::into_inner);
        if owners.len() >= SERVER_LIMIT
            || owners.iter().filter(|id| **id == owner).count() >= OWNER_LIMIT
        {
            return Err(HttpError::Status {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: "STREAM_LIMIT",
                message: "Too many open change streams. Retry later or poll for changes.",
            });
        }
        owners.push(owner);
        Ok(Self {
            active: Arc::clone(active),
            owner,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut owners = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = owners.iter().position(|id| *id == self.owner) {
            owners.swap_remove(index);
        }
    }
}

/// Self-hosted servers send a cursor event immediately and on changes.
/// The data is the decimal cursor. Compare it with the last observation
/// and refetch on a difference. Reconnect after the 60-second deadline.
#[utoipa::path(
    get, path = "/api/v1/changes/stream", tag = "changes",
    operation_id = "streamChanges",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Owner-scoped cursor events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Unexpected query parameters", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 429, description = "Too many open streams", body = ErrorResponse)
    )
)]
async fn subscribe(
    State(state): State<AppState>,
    Extension(streams): Extension<Streams>,
    caller: Caller,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<impl IntoResponse, HttpError> {
    changes::validate(query)?;
    let slot = Slot::acquire(&streams.active, caller.user_id)?;
    let session = Arc::new(streams.verifier.session(caller, headers)?);
    let changes = state.changes;
    let events = events(
        slot,
        streams.shutdown.subscribe(),
        LIFETIME,
        POLL,
        move || {
            let changes = Arc::clone(&changes);
            let session = Arc::clone(&session);
            async move {
                let cursor = changes.cursor(caller.user_id).await.ok()?;
                // Authorization may have changed while this read was pending.
                session.valid().await.then_some(cursor)
            }
        },
    );
    Ok((
        [("x-accel-buffering", "no")],
        Sse::new(events).keep_alive(KeepAlive::default()),
    ))
}

type Request = oneshot::Sender<i64>;

// Only the worker owns the credential. Its deadline runs independently of
// HTTP body polling, including when a slow reader stops consuming events.
fn events<F, Fut>(
    slot: Slot,
    mut shutdown: watch::Receiver<bool>,
    lifetime: Duration,
    poll: Duration,
    read: F,
) -> impl Stream<Item = Result<Event, Infallible>>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = Option<i64>> + Send + 'static,
{
    let deadline = Instant::now() + lifetime;
    let (requests, demand) = mpsc::channel(1);
    let stopped = shutdown.clone();
    tokio::spawn(async move {
        let _slot = slot;
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => {},
            () = sleep_until(deadline) => {},
            () = serve(demand, poll, read) => {},
        }
    });

    stream::unfold((requests, stopped), move |(requests, stopped)| async move {
        let (reply, result) = oneshot::channel();
        requests.send(reply).await.ok()?;
        let cursor = result.await.ok()?;
        if Instant::now() >= deadline || *stopped.borrow() {
            return None;
        }
        let event = Event::default().event("cursor").data(cursor.to_string());
        Some((Ok(event), (requests, stopped)))
    })
}

async fn serve<F, Fut>(mut demand: mpsc::Receiver<Request>, poll: Duration, mut read: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<i64>>,
{
    let mut ticks = interval(poll);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut previous = None;
    while let Some(mut reply) = demand.recv().await {
        loop {
            let next = tokio::select! {
                biased;
                () = reply.closed() => return,
                cursor = async { ticks.tick().await; read().await } => cursor,
            };
            let Some(cursor) = next else { return };
            if previous != Some(cursor) {
                if reply.send(cursor).is_err() {
                    return;
                }
                previous = Some(cursor);
                break;
            }
        }
    }
}
