//! Carry the verified session and the path used by CanEdit through each write transaction.

use async_trait::async_trait;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use milestones_core::DomainResult;
use milestones_database::repositories::{WriteSession, with_write_session};
use milestones_middleware::{Caller, HttpError, StreamSession, StreamVerifier};
use milestones_planning::input::shared_target;
use uuid::Uuid;

struct Session(StreamSession);

#[async_trait]
impl WriteSession for Session {
    async fn identity(&self) -> DomainResult<(Uuid, String)> {
        self.0.write_identity().await
    }
}

pub(super) async fn authorize(
    State(verifier): State<StreamVerifier>,
    caller: Caller,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    if request.method().is_safe() {
        return Ok(next.run(request).await);
    }
    let (mut parts, body) = request.into_parts();
    let session = Session(verifier.session(caller, parts.headers.clone())?);
    // A route without a goal or project can only write the caller's own planning data.
    let target = shared_target(&mut parts, &()).await.ok();
    let handler = next.run(Request::from_parts(parts, body));
    Ok(with_write_session(caller.user_id, target, session, handler).await)
}
