//! Application identity and errors at the rsauth boundary.

pub mod browser;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
pub use rsauth::HttpError as AuthRejection;
use rsauth::{AuthError, AuthUser};
use uuid::Uuid;

use crate::error_handler::HttpError;

/// The account loaded by the guard for this request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Caller {
    pub user_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state)
            .await
            .map_err(HttpError::Auth)?;
        Ok(Self {
            user_id: user.user_id.as_uuid(),
        })
    }
}

impl From<AuthError> for HttpError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error.into())
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use axum::http::header::{RETRY_AFTER, WWW_AUTHENTICATE};
    use axum::response::IntoResponse;

    use super::*;

    #[test]
    fn preserves_provider_rejection_headers() {
        let unauthorized = HttpError::from(AuthError::Unauthorized).into_response();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(unauthorized.headers()[WWW_AUTHENTICATE], "Bearer");

        let limited = HttpError::from(AuthError::RateLimited {
            retry_after_secs: 12,
        })
        .into_response();
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()[RETRY_AFTER], "12");
    }
}
