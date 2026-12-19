use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use milestones_contracts::{ErrorResponse, ListResponse, SearchHitDto};
use milestones_core::{DomainError, SearchHit, SearchTarget};
use milestones_middleware::{Caller, HttpError};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::check_expected_owner;
use crate::routes::input::Page;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(search))
        .route_layer(axum::middleware::from_fn(check_expected_owner))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct Search {
    /// One to eight word prefixes, up to 64 folded characters each. All must match.
    /// Case and Latin accents are folded. Punctuation separates words.
    #[param(min_length = 1, max_length = 256, example = "launch cafe")]
    q: String,
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
}

fn dto(hit: SearchHit) -> SearchHitDto {
    let id = hit.id.to_string();
    let revision = hit.revision.to_string();
    let title = hit.title;
    match hit.target {
        SearchTarget::Goal => SearchHitDto::Goal {
            id,
            title,
            revision,
        },
        SearchTarget::Project => SearchHitDto::Project {
            id,
            title,
            revision,
        },
        SearchTarget::Task { project_id } => SearchHitDto::Task {
            id,
            title,
            revision,
            project_id: project_id.to_string(),
        },
    }
}

/// Search live goals, nonarchived projects and their top-level tasks, including completed tasks.
/// Each distinct prefix scores once at its highest weight, with titles worth three,
/// assigned label names two and descriptions or project README one. Ties use goal,
/// project, task order and then ascending ID.
#[utoipa::path(
    get, path = "/api/v1/search", tag = "search",
    operation_id = "search",
    security(("bearerAuth" = [])),
    params(Search, Page),
    responses(
        (status = 200, description = "Matching planning items in relevance order", body = ListResponse<SearchHitDto>),
        (status = 400, description = "Invalid search terms or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn search(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<Search>, QueryRejection>,
) -> Result<Json<ListResponse<SearchHitDto>>, HttpError> {
    let Query(input) =
        query.map_err(|_| DomainError::validation("Enter search terms and valid pagination."))?;
    let page = Page {
        limit: input.limit,
        offset: input.offset,
    }
    .options()?;
    let found = state.search.search(caller.user_id, &input.q, page).await?;
    Ok(Json(ListResponse {
        items: found.items.into_iter().map(dto).collect(),
        total: found.total,
    }))
}
