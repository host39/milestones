//! Queue planning reads before checkout. A busy account waits on its own
//! semaphore first, without reserving pool slots from other accounts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use milestones_middleware::Caller;
use tokio::sync::Semaphore;
use uuid::Uuid;

pub(super) struct Limits {
    all: Semaphore,
    per_account: usize,
    active: Mutex<HashMap<Uuid, Weak<Semaphore>>>,
}

impl Limits {
    pub(super) fn new(pool_size: u32) -> Arc<Self> {
        // Leave capacity for sign-in, health and cancellation. Tiny test pools
        // still need to admit at least one read.
        let available = (pool_size as usize).saturating_sub(2).max(1);
        Arc::new(Self {
            all: Semaphore::new(available),
            per_account: (available / 2).clamp(1, 3),
            active: Mutex::default(),
        })
    }

    fn account(&self, user: Uuid) -> Arc<Semaphore> {
        let mut active = self.active.lock().expect("planning reads");
        active.retain(|_, entry| entry.strong_count() > 0);
        if let Some(permits) = active.get(&user).and_then(Weak::upgrade) {
            return permits;
        }
        let permits = Arc::new(Semaphore::new(self.per_account));
        active.insert(user, Arc::downgrade(&permits));
        permits
    }
}

pub(super) async fn limit(
    State(limits): State<Arc<Limits>>,
    caller: Caller,
    request: Request,
    next: Next,
) -> Response {
    if !request.method().is_safe() {
        return next.run(request).await;
    }
    let account = limits.account(caller.user_id);
    let _account = account.acquire().await.expect("open account semaphore");
    let _all = limits.all.acquire().await.expect("open planning semaphore");
    next.run(request).await
}
