//! Carry the verified session through each write transaction.

use async_trait::async_trait;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use milestones_core::DomainResult;
use milestones_database::repositories::{WriteSession, with_write_session};
use milestones_middleware::{Caller, HttpError, StreamSession, StreamVerifier};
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
    let session = Session(verifier.session(caller, request.headers().clone())?);
    Ok(with_write_session(caller.user_id, session, next.run(request)).await)
}
