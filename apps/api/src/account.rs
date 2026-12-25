//! Bind password changes to the account that the browser or installed app expects.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use milestones_middleware::{HttpError, deadline::within};
use milestones_planning::OWNER_HEADER;
use rsauth::{AuthError, AuthMethod, AuthService, RsAuth, bearer};
use tower::ServiceExt;

use crate::{AppState, BrowserRequest};

const PASSWORD_START: &str = "/api/auth/opaque/password/start";
const PASSWORD_FINISH: &str = "/api/auth/opaque/password/finish";

#[derive(Clone, Copy)]
struct DevicePassword;

/// The installed app requires these paths so an older deployment fails before a password changes.
pub(crate) fn device_passwords(provider: Router) -> Router<AppState> {
    let finish = provider.clone();
    Router::new()
        .route(
            "/api/v1/account/password/start",
            post(move |request| device_password(provider, PASSWORD_START, request)),
        )
        .route(
            "/api/v1/account/password/finish",
            post(move |request| device_password(finish, PASSWORD_FINISH, request)),
        )
}

async fn device_password(provider: Router, path: &'static str, mut request: Request) -> Response {
    *request.uri_mut() = Uri::from_static(path);
    request.extensions_mut().insert(DevicePassword);
    provider
        .oneshot(request)
        .await
        .expect("infallible auth router")
}

pub(crate) fn service(auth: &RsAuth) -> Arc<AuthService> {
    Arc::clone(auth.service())
}

pub(crate) async fn guard(
    State(auth): State<Arc<AuthService>>,
    request: Request,
    next: Next,
) -> Response {
    let guarded = request.extensions().get::<BrowserRequest>().is_some()
        || request.extensions().get::<DevicePassword>().is_some();
    if !(guarded
        && request.method() == Method::POST
        && matches!(request.uri().path(), PASSWORD_START | PASSWORD_FINISH))
    {
        return next.run(request).await;
    }
    within(async {
        match proceed(&auth, request, next).await {
            Ok(response) => response,
            Err(error) => error.into_response(),
        }
    })
    .await
}

async fn proceed(auth: &AuthService, request: Request, next: Next) -> Result<Response, HttpError> {
    let headers = request.headers();
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer)
        .ok_or(AuthError::Unauthorized)?;
    let caller = auth.verify(token).await?;
    caller.require_sign_in()?;
    if request.extensions().get::<DevicePassword>().is_some()
        && caller.method != AuthMethod::Password
    {
        return Err(HttpError::Status {
            status: StatusCode::FORBIDDEN,
            message: "Change your password with your sign-in provider.",
            code: "PASSWORD_PROVIDER_MANAGED",
        });
    }
    let owner = caller.user_id.as_uuid();
    if !headers
        .get_all(OWNER_HEADER)
        .iter()
        .eq([owner.to_string().as_str()])
    {
        return Err(HttpError::Status {
            status: StatusCode::PRECONDITION_FAILED,
            message: "The signed-in account has changed. Check your account and try again.",
            code: "ACCOUNT_CHANGED",
        });
    }
    Ok(next.run(request).await)
}
