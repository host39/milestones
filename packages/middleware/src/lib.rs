//! HTTP cross-cutting concerns for axum apps.
//!
//! Layer order in `apps/api` (outermost first): [`cors()`], [`security_headers()`],
//! [`request_id()`], [`request_logger()`], [`catch_panics()`], then [`deadline()`] and the provider
//! guard per route group. Handlers return `Result<_, HttpError>` and let [`HttpError`] map domain errors to status codes and the shared error body.
//!
//! This crate must not depend on `milestones-database`.

pub mod auth;
pub mod cors;
pub mod deadline;
pub mod error_handler;
pub mod extract;
pub mod headers;
pub mod panics;
pub mod request_id;
pub mod request_logger;

pub use crate::auth::browser::{
    BrowserAuth, WebOrigin, browser_only_forward, browser_session, forward_auth_path,
};
pub use crate::auth::connect::{Connection, Connections, WebSession, random_code};
pub use crate::auth::{Caller, People, StreamSession, StreamVerifier, TokenCaller};
pub use crate::cors::{CorsOptions, VIEW_REVISION_HEADER, cors, origin};
pub use crate::deadline::{REQUEST_TIMEOUT, deadline};
pub use crate::error_handler::{HttpError, method_not_allowed, not_found};
pub use crate::extract::JsonBody;
pub use crate::headers::security_headers;
pub use crate::panics::catch_panics;
pub use crate::request_id::{REQUEST_ID_HEADER, request_id};
pub use crate::request_logger::request_logger;
