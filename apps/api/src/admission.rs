//! A caller waits for their own turn before they can use shared capacity.
//! Keep the turn during transfer and the shared permit only during work.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use axum::http::StatusCode;
use milestones_middleware::HttpError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

const STAGING_ACCOUNTS: usize = 16;

pub(crate) struct Queue {
    code: &'static str,
    workers: Arc<Semaphore>,
    staging: bool,
    accounts: Mutex<HashMap<Uuid, Weak<Account>>>,
}

struct Account {
    requests: Arc<Semaphore>,
    active: Arc<Semaphore>,
}

pub(crate) struct Turn {
    _account: Arc<Account>,
    _request: OwnedSemaphorePermit,
    _active: OwnedSemaphorePermit,
}

pub(crate) struct Work {
    _caller: Turn,
    _worker: OwnedSemaphorePermit,
}

impl Queue {
    pub fn new(workers: usize, code: &'static str) -> Self {
        Self {
            code,
            workers: Arc::new(Semaphore::new(workers)),
            staging: false,
            accounts: Mutex::default(),
        }
    }

    pub fn uploads(workers: usize, code: &'static str) -> Self {
        Self {
            staging: true,
            ..Self::new(workers, code)
        }
    }

    fn account(&self, actor: Uuid) -> Result<Arc<Account>, HttpError> {
        let mut accounts = self.accounts.lock().expect("request queues");
        accounts.retain(|_, entry| entry.strong_count() > 0);
        if let Some(account) = accounts.get(&actor).and_then(Weak::upgrade) {
            return Ok(account);
        }
        if self.staging && accounts.len() >= STAGING_ACCOUNTS {
            return Err(HttpError::Status {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: self.code,
                message: "All upload staging slots are in use. Try again later.",
            });
        }
        let account = Arc::new(Account {
            requests: Arc::new(Semaphore::new(2)),
            active: Arc::new(Semaphore::new(1)),
        });
        accounts.insert(actor, Arc::downgrade(&account));
        Ok(account)
    }

    pub async fn reserve(&self, actor: Uuid) -> Result<Turn, HttpError> {
        let account = self.account(actor)?;
        let request = account.requests.clone().try_acquire_owned().map_err(|_| {
            HttpError::Status {
                status: StatusCode::TOO_MANY_REQUESTS,
                code: self.code,
                message: "This account has a request running and one waiting. Try again after one finishes.",
            }
        })?;
        let active = account
            .active
            .clone()
            .acquire_owned()
            .await
            .expect("open queue");
        Ok(Turn {
            _account: account,
            _request: request,
            _active: active,
        })
    }

    pub async fn worker(&self) -> OwnedSemaphorePermit {
        self.workers
            .clone()
            .acquire_owned()
            .await
            .expect("open worker pool")
    }

    pub async fn start(&self, turn: Turn) -> Work {
        Work {
            _caller: turn,
            _worker: self.worker().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[tokio::test]
    async fn cancelling_a_transfer_releases_its_staging_slot() {
        let queue = Queue::uploads(1, "BUSY");
        let mut transfers = Vec::new();
        for _ in 0..STAGING_ACCOUNTS {
            transfers.push(queue.reserve(Uuid::now_v7()).await.unwrap());
        }
        let next = Uuid::now_v7();
        assert!(matches!(
            queue.reserve(next).await,
            Err(HttpError::Status { code: "BUSY", .. })
        ));
        drop(transfers.pop());
        assert!(queue.reserve(next).await.is_ok());
    }

    #[tokio::test]
    async fn stalled_bodies_and_waiters_never_take_shared_capacity() {
        let queue = Queue::new(1, "BUSY");
        let account = Uuid::now_v7();
        let body = queue.reserve(account).await.unwrap();
        let mut waiting = Box::pin(queue.reserve(account));
        assert!(waiting.as_mut().now_or_never().is_none());
        assert!(matches!(
            queue.reserve(account).await,
            Err(HttpError::Status { code: "BUSY", .. })
        ));
        let other = queue.reserve(Uuid::now_v7()).await.unwrap();
        let Some(running) = queue.start(other).now_or_never() else {
            panic!("a slow sender blocked another account");
        };
        drop(waiting);
        let mut next = Box::pin(queue.reserve(account));
        assert!(next.as_mut().now_or_never().is_none());
        drop(body);
        let mut ready = Box::pin(queue.start(next.await.unwrap()));
        assert!(ready.as_mut().now_or_never().is_none());
        drop(running);
        assert!(ready.now_or_never().is_some());
    }
}
