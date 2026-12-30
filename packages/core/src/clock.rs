//! Time and ordered identifiers for the local planning engine.

use jiff::Timestamp;
use uuid::Uuid;

#[cfg(target_family = "wasm")]
thread_local! {
    static HOST: std::cell::Cell<Option<fn() -> Timestamp>> = const { std::cell::Cell::new(None) };
    static SEQUENCE: uuid::ContextV7 = const { uuid::ContextV7::new() };
}

/// A standalone WebAssembly host provides its own clock. Browser bindings use the browser clock.
#[cfg(target_family = "wasm")]
pub fn bind(host: fn() -> Timestamp) {
    HOST.set(Some(host));
}

pub fn now() -> Timestamp {
    #[cfg(target_family = "wasm")]
    if let Some(host) = HOST.get() {
        return host();
    }
    Timestamp::now()
}

pub fn identifier() -> Uuid {
    #[cfg(target_family = "wasm")]
    if let Some(host) = HOST.get() {
        let now = host();
        let seconds = u64::try_from(now.as_second()).unwrap_or_default();
        let nanos = u32::try_from(now.subsec_nanosecond()).unwrap_or_default();
        return SEQUENCE
            .with(|sequence| Uuid::new_v7(uuid::Timestamp::from_unix(sequence, seconds, nanos)));
    }
    Uuid::now_v7()
}
