//! How often an account may look others up to invite them. The answer tells whether an account
//! exists, so without a limit the owner of any goal or project could try out usernames and addresses.

use std::collections::HashMap;
use std::sync::Mutex;

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use crate::{DomainError, DomainResult};

pub const INVITE_LIMITED: &str = "INVITE_RATE_LIMITED";
/// Pending offers across both kinds of membership. Accepted shares do not count.
pub const MAX_PENDING: i64 = 32;
const LOOKUPS: u32 = 20;
const WINDOW: SignedDuration = SignedDuration::from_mins(10);

struct Window {
    // Browsers have no `std::time::Instant`, and this runs on the devices of encrypted accounts.
    start: Timestamp,
    used: u32,
}

/// Counts in memory, per process: a restart starts over.
#[derive(Default)]
pub struct InviteLimit(Mutex<HashMap<Uuid, Window>>);

impl InviteLimit {
    /// Counts one lookup of `caller` at `now`, or refuses it.
    pub fn count(&self, caller: Uuid, now: Timestamp) -> DomainResult<()> {
        let mut windows = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        windows.retain(|_, window| now.duration_since(window.start) < WINDOW);
        let window = windows.entry(caller).or_insert(Window {
            start: now,
            used: 0,
        });
        if window.used == LOOKUPS {
            let wait = WINDOW - now.duration_since(window.start);
            return Err(DomainError::business_rule(
                "You have invited many people in a short time. Try again in a few minutes.",
                INVITE_LIMITED,
            )
            .with_context("retryAfterSecs", wait.as_secs()));
        }
        window.used += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_caller_past_the_limit_until_the_window_ends() {
        let limit = InviteLimit::default();
        let (caller, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let start = crate::clock::now();
        for _ in 0..LOOKUPS {
            limit.count(caller, start).expect("within the limit");
        }
        let error = limit.count(caller, start).expect_err("past the limit");
        assert_eq!(error.code(), INVITE_LIMITED);
        assert_eq!(error.context()["retryAfterSecs"], 600);
        limit.count(other, start).expect("counted on its own");
        limit
            .count(caller, start + WINDOW)
            .expect("a new window has begun");
    }
}
