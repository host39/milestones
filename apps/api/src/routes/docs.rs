//! OpenAPI metadata for the API, with an optional local Swagger UI.

use milestones_contracts::ErrorResponse;
use utoipa::OpenApi;

#[cfg(feature = "docs")]
mod ui;
#[cfg(feature = "docs")]
pub use self::ui::router;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Milestones API",
        version = "0.0.0",
        description = "HTTP API built from the Milestones starter."
    ),
    tags((name = "health", description = "Liveness and readiness checks")),
    components(schemas(ErrorResponse))
)]
pub struct ApiDoc;
