use super::*;

use std::future::{pending, ready};

use futures_util::StreamExt;
use http_body_util::BodyExt;
use tokio::time::{sleep, timeout};

use crate::helpers::bootstrap::Runtime;
use crate::helpers::testing::{app_for, config, get};

const TICK: Duration = Duration::from_millis(2);
const WAIT: Duration = Duration::from_secs(2);

fn slot(active: &Arc<Mutex<Vec<Uuid>>>) -> Slot {
    Slot::acquire(active, Uuid::from_u128(1)).expect("available")
}

async fn released(active: &Arc<Mutex<Vec<Uuid>>>) {
    timeout(WAIT, async {
        loop {
            if active.lock().expect("slots").is_empty() {
                return;
            }
            sleep(TICK).await;
        }
    })
    .await
    .expect("worker released its slot");
}

#[tokio::test]
async fn lambda_only_advertises_polling() {
    let app = app_for(config(), Runtime::Lambda).await;
    let docs = get(app.clone(), "/doc").await;
    assert!(docs.body["paths"]["/api/v1/changes"].is_object());
    assert!(docs.body["paths"]["/api/v1/changes/stream"].is_null());
    assert!(docs.body["paths"]["/api/v1/ai/providers/{provider}/chat"].is_null());
    assert_eq!(
        get(app.clone(), "/api/v1/changes").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(app, "/api/v1/changes/stream").await.status,
        StatusCode::NOT_FOUND
    );
}

#[test]
fn limits_are_shared_and_returned_on_drop() {
    let active = Arc::default();
    let slots: Vec<_> = (0..OWNER_LIMIT).map(|_| slot(&active)).collect();
    assert!(Slot::acquire(&active, Uuid::from_u128(1)).is_err());
    drop(slots);
    let slots: Vec<_> = (1..=SERVER_LIMIT)
        .map(|id| Slot::acquire(&active, Uuid::from_u128(id as u128)).expect("available"))
        .collect();
    assert!(Slot::acquire(&active, Uuid::from_u128(999)).is_err());
    drop(slots);
    assert!(active.lock().expect("slots").is_empty());
}

#[tokio::test]
async fn emits_only_initial_and_changed_cursors_until_failure() {
    let active = Arc::default();
    let stop = watch::Sender::new(false);
    let mut values = [Some(0), Some(0), Some(5), None, Some(6)].into_iter();
    let body = Sse::new(events(
        slot(&active),
        stop.subscribe(),
        WAIT,
        TICK,
        move || ready(values.next().flatten()),
    ))
    .into_response()
    .into_body();
    let bytes = body.collect().await.expect("event body").to_bytes();
    assert_eq!(
        bytes,
        "event: cursor\ndata: 0\n\nevent: cursor\ndata: 5\n\n"
    );
    released(&active).await;
}

#[tokio::test]
async fn idle_body_cannot_hold_a_worker_past_its_deadline() {
    let active = Arc::default();
    let stop = watch::Sender::new(false);
    let held = Arc::new(0_i64);
    let credential = Arc::downgrade(&held);
    let mut body = Box::pin(events(
        slot(&active),
        stop.subscribe(),
        TICK,
        TICK,
        move || ready(Some(*held)),
    ));
    released(&active).await;
    assert!(credential.upgrade().is_none());
    assert!(body.next().await.is_none());
}

#[tokio::test]
async fn shutdown_and_disconnect_cancel_inflight_reads() {
    for shutdown in [false, true] {
        let active = Arc::default();
        let stop = watch::Sender::new(false);
        let (started, reading) = oneshot::channel();
        let mut started = Some(started);
        let mut body = Box::pin(events(
            slot(&active),
            stop.subscribe(),
            LIFETIME,
            TICK,
            move || {
                started.take().expect("one read").send(()).expect("reader");
                pending()
            },
        ));
        tokio::select! {
            _ = body.next() => panic!("read should block"),
            result = reading => result.expect("read started"),
        }
        if shutdown {
            stop.send_replace(true);
            assert!(
                timeout(WAIT, body.next())
                    .await
                    .expect("shutdown")
                    .is_none()
            );
        }
        drop(body);
        released(&active).await;
    }
}
