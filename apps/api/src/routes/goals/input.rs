use axum::extract::{FromRequestParts, Path};
use axum::http::header::IF_MATCH;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use milestones_core::{DEFAULT_PAGE_OFFSET, DEFAULT_PAGE_SIZE, DomainError, PaginationOptions};
use milestones_middleware::HttpError;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct Page {
    #[param(default = json!(DEFAULT_PAGE_SIZE), minimum = 1, maximum = 100)]
    limit: Option<u32>,
    #[param(
        default = json!(DEFAULT_PAGE_OFFSET),
        format = Int64,
        minimum = 0,
        maximum = 4_294_967_295u32
    )]
    offset: Option<u32>,
}

impl Page {
    pub fn options(self) -> Result<PaginationOptions, DomainError> {
        let defaults = PaginationOptions::default();
        let limit = self.limit.unwrap_or(defaults.limit);
        if !(1..=100).contains(&limit) {
            return Err(
                DomainError::validation("Enter a limit between 1 and 100.").with_field("limit")
            );
        }
        Ok(PaginationOptions {
            limit,
            offset: self.offset.unwrap_or(defaults.offset),
        })
    }
}

pub struct GoalId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for GoalId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        Path::<String>::from_request_parts(parts, state)
            .await
            .ok()
            .and_then(|Path(value)| Uuid::try_parse(&value).ok())
            .map(GoalId)
            .ok_or_else(|| {
                DomainError::validation("Enter a valid goal ID.")
                    .with_field("goalId")
                    .into()
            })
    }
}

pub struct IfMatch(pub i64);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, HttpError> {
        revision(&parts.headers).map(IfMatch)
    }
}

fn revision(headers: &HeaderMap) -> Result<i64, HttpError> {
    let mut values = headers.get_all(IF_MATCH).iter();
    let value = values.next().ok_or(HttpError::Status {
        status: StatusCode::PRECONDITION_REQUIRED,
        message: "Send the goal's ETag in If-Match.",
        code: "PRECONDITION_REQUIRED",
    })?;
    value
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix('"')?.strip_suffix('"'))
        .filter(|digits| values.next().is_none() && !digits.starts_with(['0', '+']))
        .and_then(|digits| digits.parse::<i64>().ok())
        .filter(|revision| *revision > 0)
        .ok_or_else(|| {
            DomainError::validation("If-Match must contain one quoted positive revision.")
                .with_field("If-Match")
                .into()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::http::HeaderValue;
    use axum::response::IntoResponse;

    #[test]
    fn accepts_one_strong_canonical_revision() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            revision(&headers).unwrap_err().into_response().status(),
            StatusCode::PRECONDITION_REQUIRED
        );
        for valid in [1, 42, i64::MAX] {
            headers.insert(IF_MATCH, format!("\"{valid}\"").parse().expect("header"));
            assert_eq!(revision(&headers).expect("revision"), valid);
        }
        headers.append(IF_MATCH, HeaderValue::from_static("\"1\""));
        assert_eq!(
            revision(&headers).unwrap_err().into_response().status(),
            StatusCode::BAD_REQUEST
        );
        for invalid in [
            "",
            "1",
            "*",
            "W/\"1\"",
            "\"0\"",
            "\"01\"",
            "\"+1\"",
            "\"-1\"",
            "\"1\", \"2\"",
            "\" 1\"",
            "\"9223372036854775808\"",
        ] {
            headers.insert(IF_MATCH, HeaderValue::from_static(invalid));
            assert_eq!(
                revision(&headers).unwrap_err().into_response().status(),
                StatusCode::BAD_REQUEST,
                "{invalid}"
            );
        }
    }
}
