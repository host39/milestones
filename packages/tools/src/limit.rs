use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use uuid::Uuid;

const WINDOW: Duration = Duration::from_secs(60);
const MAX_REQUESTS: u32 = 120;

/// Requests per connection and minute, in this process only.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<Uuid, (Instant, u32)>>);

impl Limiter {
    /// Count a request, or return how long the connection has to wait.
    pub fn admit(&self, connection: Uuid, now: Instant) -> Result<(), Duration> {
        let mut windows = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Only signed-in connections get here, so the map stays as small as the number of active ones.
        windows.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
        let (start, count) = windows.entry(connection).or_insert((now, 0));
        if *count == MAX_REQUESTS {
            return Err(WINDOW - now.duration_since(*start));
        }
        *count += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_waits_for_its_own_window() {
        let limiter = Limiter::default();
        let (busy, other) = (
            milestones_core::clock::identifier(),
            milestones_core::clock::identifier(),
        );
        let start = Instant::now();
        for _ in 0..MAX_REQUESTS {
            limiter.admit(busy, start).expect("within the limit");
        }
        let later = start + Duration::from_secs(20);
        assert_eq!(limiter.admit(busy, later), Err(Duration::from_secs(40)));
        limiter.admit(other, later).expect("separate limit");
        limiter.admit(busy, start + WINDOW).expect("next window");
    }
}
