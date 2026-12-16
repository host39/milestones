# OpenAPI Documentation

The API uses [`utoipa`](https://docs.rs/utoipa) and [`utoipa-axum`](https://docs.rs/utoipa-axum) to generate an OpenAPI 3.1 document from route annotations and contract types.

## Viewing the Spec

Open these endpoints while the API is running locally.

- [OpenAPI JSON](http://localhost:3000/doc)
- [Swagger UI](http://localhost:3000/ui)

Both endpoints are public. The specification includes the RSAuth routes under `/api/auth` and `/api/admin`. Signed-in routes use the `bearerAuth` security scheme.

The API serves the bundled Swagger UI assets locally. The explorer disables the remote validator and uses a Content Security Policy that restricts scripts and network connections to the API origin. A Chromium smoke test rendered the RSAuth routes with requests only to that origin.

## Core Planning Routes

Under `/api/v1`, an RSAuth bearer session scopes requests to the account. Nested routes also check the project and immediate parent. Responses use `Cache-Control: private, no-store`.

- `/goals` and `/projects` provide CRUD. Use `/goals/{goalId}/project-counts` for the three project status counts and `/projects/{projectId}/progress` or `/projects/{projectId}/weighted-progress` for project progress.
- `/projects/{projectId}/tasks` provides task CRUD. A task's `/subtasks` collection provides leaf subtask CRUD. Its `/progress` endpoint counts immediate children.
- `/labels` provides shared and project-scoped label CRUD. Projects list both scopes at `/available-labels`. Tasks and subtasks list, add and remove labels at `/label-assignments`.
- `/dependencies` provides CRUD for directed edges between projects, tasks and subtasks. Both endpoints must be live and owned by the same caller.
- Tasks and subtasks list and upload files at `/attachments`. Use `multipart/form-data` with one named `file` field. At `/attachments/{attachmentId}`, `GET` downloads the original bytes as `application/octet-stream`, `PATCH` renames the file and `DELETE` removes it. Attachment routes return `503` when [storage is disabled](./env.md#attachment-storage).

Send the item's strong quoted `ETag` as `If-Match` for updates and deletions, including assignment removal and attachment rename or deletion. Creating a task requires its project's current `ETag`. Creating a subtask requires its parent task's current `ETag`. Missing, malformed and stale preconditions return `428`, `400` and `412` respectively. Read the parent again after changing its child membership or progress to get its current revision.

## Adding a Documented Route

1. Define request and response DTOs in `packages/contracts` with `ToSchema` (see [ADR-004](./adr/004-contracts-and-type-sharing.md)).
2. Annotate the handler and register it with `routes!`:

   ```rust
   use axum::Json;
   use axum::extract::{Path, State};
   use milestones_contracts::{DetailsResponse, WidgetDto};
   use milestones_middleware::HttpError;
   use utoipa_axum::router::OpenApiRouter;
   use utoipa_axum::routes;

   use crate::config::AppState;

   pub fn router() -> OpenApiRouter<AppState> {
       OpenApiRouter::new().routes(routes!(get))
   }

   #[utoipa::path(
       get,
       path = "/api/v1/widgets/{widgetId}",
       tag = "widgets",
       params(("widgetId" = String, Path, description = "Widget id")),
       responses(
           (status = OK, body = DetailsResponse<WidgetDto>),
           (status = NOT_FOUND, body = milestones_contracts::ErrorResponse)
       )
   )]
   pub async fn get(
       State(state): State<AppState>,
       Path(widget_id): Path<String>,
   ) -> Result<Json<DetailsResponse<WidgetDto>>, HttpError> {
       let widget = state.widgets.get(&widget_id).await?;
       Ok(Json(DetailsResponse { data: widget.into() }))
   }
   ```

3. Merge the router in `apps/api/src/routes/mod.rs` (`.merge(widgets::router())`) and add a tag to `ApiDoc` in `apps/api/src/routes/docs.rs`.
4. Restart the API and refresh `/ui` to see the new operation.

Routes registered with `routes!` share one handler function per path and method, and `split_for_parts` turns the collected router into the axum `Router` plus the OpenAPI document.

## Health Routes (Reference)

See [`apps/api/src/routes/health.rs`](../apps/api/src/routes/health.rs) for the current example using `HealthResponse` and `ReadyResponse` from `milestones-contracts`.
