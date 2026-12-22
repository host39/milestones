//! HTTP cross-cutting concerns for axum apps.
//!
//! Layer order in `apps/api` (outermost first): [`cors()`], [`security_headers()`],
//! [`request_id()`], [`request_logger()`], [`catch_panics()`], then [`deadline()`] and the provider
//! guard per route group. Handlers return `Result<_, HttpError>` and let [`HttpError`] map domain errors to status codes and the shared error body.
//!
//! Without the `server` feature only the caller, the error body and the JSON extractor are left, for
//! the planning routes on an unlocked device.
//!
//! This crate must not depend on `milestones-database`.

pub mod auth;
#[cfg(feature = "server")]
pub mod cors;
#[cfg(feature = "server")]
pub mod deadline;
pub mod error_handler;
pub mod extract;
#[cfg(feature = "server")]
pub mod headers;
#[cfg(feature = "server")]
pub mod panics;
#[cfg(feature = "server")]
pub mod request_id;
#[cfg(feature = "server")]
pub mod request_logger;

#[cfg(feature = "server")]
pub use crate::auth::browser::{
    BrowserAuth, WebOrigin, browser_only_forward, browser_session, forward_auth_path,
};
#[cfg(feature = "server")]
pub use crate::auth::connect::{Connection, Connections, WebSession, random_code};
pub use crate::auth::{Caller, Directory, People, Person};
#[cfg(feature = "server")]
pub use crate::auth::{StreamSession, StreamVerifier, TokenCaller};
#[cfg(feature = "server")]
pub use crate::cors::{CorsOptions, cors, origin};
#[cfg(feature = "server")]
pub use crate::deadline::{REQUEST_TIMEOUT, deadline};
pub use crate::error_handler::{HttpError, method_not_allowed, not_found};
pub use crate::extract::JsonBody;
#[cfg(feature = "server")]
pub use crate::headers::security_headers;
#[cfg(feature = "server")]
pub use crate::panics::catch_panics;
#[cfg(feature = "server")]
pub use crate::request_id::{REQUEST_ID_HEADER, request_id};
#[cfg(feature = "server")]
pub use crate::request_logger::request_logger;

/// The revision of the saved view a page of tasks was read with.
pub const VIEW_REVISION_HEADER: axum::http::HeaderName =
    axum::http::HeaderName::from_static("x-view-revision");
