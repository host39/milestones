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

## Sharing

An owner shares a goal or a project with other accounts on the same server. Sharing a goal covers every project in it, also the projects added later. Tasks and subtasks follow their project and are never shared one by one.

| Role | Can |
| --- | --- |
| `owner` | Do everything: invite, remove and change roles, edit or delete the goal or project, its views, fields and dependencies |
| `editor` | Create, edit, complete, assign and delete tasks and subtasks, add comments, labels and files |
| `viewer` | Read everything the editors read |

- `GET /api/v1/goals/{goalId}/members` and `GET /api/v1/projects/{projectId}/members` list the owner and everyone who joined. Only the owner also sees the open invitations.
- `POST` on the same path invites an account by username or by its verified email address. An unknown account answers `422` with `ACCOUNT_NOT_FOUND`. A goal or project holds up to 50 people.
- `PATCH .../members/{accountId}` changes a role and `DELETE` removes a person. Members can only delete their own membership.
- `GET /api/v1/invitations` lists the invitations waiting for the signed-in account. An invitation gives no access until it is accepted.
- `GET /api/v1/shared` lists the goals and projects shared with the account, with the owner and the role.
- Without access, every route answers `404`, as if the goal or project did not exist.

`PUT` on a task's or subtask's `/assignees` route replaces the people assigned to it, up to 10 of the project's members. A person who leaves or is removed loses the assignments in that project.

Filters find the people on a task with `assignee:<username>`, `assignee:@me`, `has:assignee` and `no:assignee`. A saved view with `assignee:@me` shows each person their own tasks. A table can be grouped by `assignee` and a board can have a swimlane for each person. `GET /api/v1/planning/open-tasks?assignedToMe=true` lists the open tasks assigned to the caller, or with an open subtask that is.

Home, planning selections and progress include the projects shared with the account. Search, the Assistant, MCP and backups cover only the account's own records. The Android app also lists only the account's own goals and projects; use the browser for shared ones.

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
