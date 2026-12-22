# OpenAPI Documentation

The API uses [`utoipa`](https://docs.rs/utoipa) and [`utoipa-axum`](https://docs.rs/utoipa-axum) to generate an OpenAPI 3.1 document from route annotations and contract types.

## Viewing the Spec

Open these endpoints while the API is running locally.

- [OpenAPI JSON](http://localhost:3000/doc)
- [Swagger UI](http://localhost:3000/ui)

Both endpoints are public. The specification includes the RSAuth routes under `/api/auth` and `/api/admin`. Signed-in routes use the `bearerAuth` security scheme.

The API exposes these routes when it was built with the `docs` feature and `ENVIRONMENT=local`. Cargo enables `docs` in local builds by default. The homelab image builds with OIDC support and omits the documentation routes. The Swagger UI uses bundled assets and restricts scripts and requests to the API origin.

## Core Planning Routes

Under `/api/v1`, an RSAuth bearer session scopes requests to the account. Nested routes also check the project and immediate parent. Responses use `Cache-Control: private, no-store`.

- `/goals` and `/projects` provide CRUD. Use `/goals/{goalId}/project-counts` for the three project status counts and `/projects/{projectId}/progress` or `/projects/{projectId}/weighted-progress` for project progress. `GET /planning/progress` lists the task counts and overdue open tasks of every active project in pages.
- `GET /goals` accepts `filter=goal:"Launch Plan"` for exact, case-sensitive titles.
- `GET /projects` applies the saved-view filter syntax to the results selected by `goalId`, `goalIds`, `unassigned` and `archived`. Use `goal:"Launch Plan"`, `has:goal` or `no:goal` for goal links. Use `is:open` for Open and In Progress or `is:done` for Completed. The `status:todo,inprogress,done` values correspond to Open, In Progress and Completed. The `start` and `due` fields accept dates such as `start:>=2028-01-01`, relative dates such as `due:<=@today+7d` using the UTC calendar day, and presence checks such as `has:start` and `no:due`. Project `due` refers to its end date.
- `/projects/{projectId}/tasks` provides task CRUD. A task's `/subtasks` collection provides leaf subtask CRUD. Its `/progress` endpoint counts immediate children.
- `/labels` provides shared and project-scoped label CRUD. Projects list both scopes at `/available-labels`. Tasks and subtasks list, add and remove labels at `/label-assignments`.
- `/dependencies` provides CRUD for directed edges between projects, tasks and subtasks. Both endpoints must be live and owned by the same caller.
- Goals, tasks and subtasks list and upload files at `/attachments` under the parent route, for example `/goals/{goalId}/attachments`. Goal files carry `goalId` and null project, task and subtask IDs. Task and subtask files carry a null `goalId`. Use `multipart/form-data` with one named `file` field. At `/attachments/{attachmentId}`, `GET` downloads the original bytes as `application/octet-stream`, `PATCH` renames the file and `DELETE` removes it. Attachment routes return `503` when [storage is disabled](./env.md#attachment-storage).

For list filters, spaces join clauses with AND, commas join values within a field with OR, and a leading minus negates the entire clause. Quote names containing spaces or commas. Omit the expression or leave it blank to apply only the other list parameters. Unsupported and malformed expressions return `400`. The filtered total is independent of page size and offset.

Send the item's strong quoted `ETag` as `If-Match` for updates and deletions, including assignment removal and attachment rename or deletion. Creating a task requires its project's current `ETag`. Creating a subtask requires its parent task's current `ETag`. Missing, malformed and stale preconditions return `428`, `400` and `412` respectively. Read the parent again after changing its child membership or progress to get its current revision.

## Shared Projects

Owners can invite an active account on the same server using the account ID from Settings. The Share dialog lists current grants and lets the owner revoke them. Recipients can open the private link or find the project in **Shared With Me**.

Existing summary grants continue to share the project title, description, status and dates. The owner can also grant read access to top-level task titles, status, priority and dates. Subtasks, task details, attachments, views and field values remain owner-only.

Owners list grants at `GET /api/v1/projects/{projectId}/readers` and opt into task access with `PUT /api/v1/projects/{projectId}/readers/{readerId}/tasks`. Recipients read that task list at `GET /api/v1/shared-projects/{projectId}/tasks`.

Owners can grant task status and priority edits with `PUT /api/v1/projects/{projectId}/readers/{readerId}/write`. Writers use `GET /api/v1/shared-projects/{projectId}/tasks/{taskId}` to read the current `ETag`, then send it as `If-Match` on a `PATCH` to that route. Activity records the signed-in writer. Revoking the grant removes both read and write access.

Top-level tasks have a paginated `/comments` collection on the owned and shared task routes. Owners and writers can post plain text. Recipients with task access can read the thread. Comments stay in the live workspace. Replacing a workspace removes its current threads along with its tasks.

Owners manage one assignee per top-level task through `GET`, `PUT` and `DELETE` on its `/assignee` route. Eligible assignees are active accounts with task access to the project. Revoking a grant clears that member’s assignments. Recipients can request a display name for each assigned task with `includeAssignees=true` on the shared task list. Assignments stay in the live workspace.

## Attachment Uploads and Previews

For a single request, post one multipart `file` to the parent's attachment collection. To send a larger file in chunks, use that same route and field for each request.

1. Send up to 4 MiB of file data per request. Set `Upload-Length` to the total file size in bytes and `Upload-Offset` to `0` for the first chunk. Keep the parent, filename, media type and total length unchanged throughout the upload.
2. On `204`, include the returned `Upload-Id` and `Upload-Offset` in the next request. Send one chunk at a time. An offset or metadata conflict returns `409`. A chunk that takes over 60 seconds to receive returns `408` and can be retried at the last acknowledged offset.
3. The final chunk returns `201` with the attachment, `Location` and `ETag`. Only completed files appear in listings and count toward the account quota. The configured file size limit applies to the whole upload.

Each account can have two pending uploads, with 16 across the server. Restart an incomplete upload after a server restart or 30 minutes of inactivity. A busy server can return `429`.

Use `GET` on an attachment with `?thumbnail=true` to preview a JPEG or PNG. The API returns a PNG up to 320 pixels on its longest side. Unsupported images and files that exceed decoding limits return `415`. Download the original by omitting the query parameter.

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
