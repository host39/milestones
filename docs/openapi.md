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

Filters accept up to 2,048 characters, 32 terms and 16 alternatives per term, with at most 64 values across the entire filter. The API queues planning reads above three per account or ten overall. List and saved-view queries have a 25-second budget. Aggregates retain their five-second budget.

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
| `editor` | Create, edit, complete, assign and delete tasks and subtasks, add comments, labels, files and status updates, delete own comments |
| `viewer` | Read the shared work and the labels used on it |

- `GET /api/v1/goals/{goalId}/members` and `GET /api/v1/projects/{projectId}/members` list the owner and everyone who joined. Only the owner also sees the open invitations.
- `POST` on the same path invites an account by username or by its verified email address. An unknown account answers `422` with `ACCOUNT_NOT_FOUND`. An account can send 20 invitations in 10 minutes (`429`, `INVITE_RATE_LIMITED`), so nobody can try out usernames. A goal or project holds up to 50 people.
- `PATCH .../members/{accountId}` changes a role and `DELETE` removes a person. Members can only delete their own membership.
- `GET /api/v1/invitations` lists pending invitations, oldest first. An account can receive up to 32 at a time (`422`, `TOO_MANY_INVITATIONS`). Older accounts above the limit can answer the first 32 to see the rest.
- Encrypted devices read `GET /api/v1/sealed/invitations` separately from `GET /api/v1/sealed/spaces`. Each invitation can include a separately encrypted title of at most 960 base64url bytes. A missing or unreadable title uses a generic label and the invitation can still be declined. Direct encrypted invitations have the same limit of 20 in 10 minutes as account lookups. The server withholds planning records until acceptance.
- For a sealed file upload, a plaintext file upload during decryption, a membership change, an invitation reply or a shared space deletion, send `?accountHistory=<uuid>` with the private history read by the caller from `GET /api/v1/sealed/spaces`. Omit it only when uploading private files before enabling encryption. A restore changes every private history. On HTTP 409 with `SEALED_HISTORY_CHANGED`, reload and review the restored records before retrying.
- Each change sent to `POST /api/v1/sealed/changes` or `POST /api/v1/sealed/restore` includes the `history` read with that space. Turning encryption off requires the private space’s `history` and `seq`. To create or move a shared space, send the private space’s `accountHistory` with the target. A successful `PUT /api/v1/sealed/spaces/{spaceId}` returns HTTP 200 with the shared space’s `data.history` for its first edit. On HTTP 409 with `SEALED_HISTORY_CHANGED`, reload and review the restored records before editing again.
- `GET /api/v1/shared` lists the goals and projects shared with the account, with the owner and the role.
- Without access, every route answers `404`, as if the goal or project did not exist.

An owner sees separate rows for direct project access and access through a goal. To remove an inherited role, delete the membership on the goal. This removes that grant from every project in the goal. Direct grants stay in place. Other members see each person once with their highest role.

Task filters, including those in saved views, treat goals the caller cannot read as absent. At `/available-labels`, owners and editors can choose from all shared labels and the project's own labels. Viewers see just the labels in use on this project's tasks and subtasks. See the [limits on encrypted sharing](./encryption.md).

The `/api/v1/changes` cursor includes all activity in each account sharing work with you and the number of open invitations. A change to a private item can move the cursor. The cursor reveals activity without identifying the affected item or its contents.

`DELETE /api/v1/projects/{projectId}/tasks/{taskId}/comments/{commentId}` lets the project owner delete a comment or its author delete it while they still have edit access. Comments have no revisions. This route needs no `If-Match` header and returns `204` on success.

`PUT` on a task's or subtask's `/assignees` route replaces the people assigned to it, up to 10 of the project's members. A person who leaves or is removed loses the assignments in that project.

Filters find the people on a task with `assignee:<username>`, `assignee:@me`, `has:assignee` and `no:assignee`. A saved view with `assignee:@me` shows each person their own tasks. A table can be grouped by `assignee` and a board can have a swimlane for each person. `GET /api/v1/planning/open-tasks?assignedToMe=true` lists the open tasks assigned to the caller, or with an open subtask that is.

### Notifications

The server tells an account when someone else assigns it to a task, mentions it in a comment or description, or comments on a task assigned to it. A mention is `@` followed by the username. A person only hears about projects they can open and never about their own work. An invitation is not a notification and stays at `/invitations` until it is answered.

- `GET /api/v1/notifications` lists them, newest first. Add `unread=true` for the unread ones. Those of deleted tasks and of projects the account can no longer open are left out.
- `PATCH /api/v1/notifications/{notificationId}` marks one read or unread, and `POST /api/v1/notifications/read` marks all of them read.
- `GET` and `PUT /api/v1/notification-settings` turn each kind on or off and list the muted projects. The settings apply to what happens next.

Notifications are deleted after 90 days.

### Status Updates

A status update says how a goal or project is going: `onTrack`, `atRisk`, `offTrack` or `complete`, with an optional Markdown note of up to 2,000 characters and optional start and target dates. They also work for goals and projects nobody shares.

- `GET` and `POST /api/v1/goals/{goalId}/status-updates` and `/api/v1/projects/{projectId}/status-updates` list and add them. The owner and editors add, and everyone reads.
- `PUT` and `DELETE .../status-updates/{updateId}` change and remove one. Only its author and the owner can.
- `GET /api/v1/status-updates` lists the newest update of every goal and project the account can open.

### What Covers Shared Projects

Home, planning selections and progress include the projects shared with the account. Search, the Assistant, MCP and backups cover only the account's own records. Comments, notifications and status updates are not in an account export. The Android app also lists only the account's own goals and projects; use the browser for shared ones.

## Requests from multiple devices

The server runs one request per signed-in account for each of these operations. A second request of the same kind waits for the first to finish, including when it comes from another device. Further requests return `429`.

| Operation | Shared capacity |
| --- | --- |
| Preview, merge or replace a backup, with or without a password | One archive |
| Read an entire account, turn encryption on or off, or restore sealed records | Two accounts |
| Append an attachment chunk | Four chunks |
| Download a backup with a password | One password operation, shared with encrypted imports |
| Send an assistant prompt | Eight prompts |

Each of the first three groups stages uploads from up to 16 accounts at a time. Transfers use private temporary files. Processing starts once the complete body has arrived. A slow download releases the password slot as soon as the key is ready.

## Attachment Uploads and Previews

For a single request, post one multipart `file` to the parent's attachment collection. To send a larger file in chunks, use that same route and field for each request.

1. Send up to 4 MiB of file data per request. Set `Upload-Length` to the total file size in bytes and `Upload-Offset` to `0` for the first chunk. Keep the parent, filename, media type and total length unchanged throughout the upload.
2. On `204`, include the returned `Upload-Id` and `Upload-Offset` in the next request. Send one chunk at a time. An offset or metadata conflict returns `409`. A chunk that takes over 60 seconds to receive returns `408` and can be retried at the last acknowledged offset.
3. The final chunk returns `201` with the attachment, `Location` and `ETag`. Only completed files appear in listings. An unfinished upload reserves its announced size against the owner’s quota. The configured file size limit applies to the whole upload.

Each uploader can have two pending uploads across all file routes, with 16 across the server. Only the uploader can resume one, even when several editors work on the same project. Restart an incomplete upload after a server restart or 30 minutes of inactivity. A busy server can return `429`.

Use `GET` on an attachment with `?thumbnail=true` to preview a JPEG or PNG. The API returns a PNG up to 320 pixels on its longest side. Unsupported images and files that exceed decoding limits return `415`. Download the original by omitting the query parameter.

## Encrypted record pages

A records page ends at the requested count or 4 MiB of stored envelope text, whichever comes first. Use the last returned `seq` as `after` until the cursor catches up or the page is empty. A short page may have a successor.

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

   use crate::Planning;

   pub fn router() -> OpenApiRouter<Planning> {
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
       State(state): State<Planning>,
       Path(widget_id): Path<String>,
   ) -> Result<Json<DetailsResponse<WidgetDto>>, HttpError> {
       let widget = state.widgets.get(&widget_id).await?;
       Ok(Json(DetailsResponse { data: widget.into() }))
   }
   ```

3. Merge the router (`.merge(widgets::router())`) in `packages/planning/src/lib.rs`, or in `apps/api/src/routes/mod.rs` when only a server can answer it, and add a tag to `ApiDoc` in `apps/api/src/routes/docs.rs`.
4. Restart the API and refresh `/ui` to see the new operation.

Routes registered with `routes!` share one handler function per path and method, and `split_for_parts` turns the collected router into the axum `Router` plus the OpenAPI document.

## Health Routes (Reference)

See [`apps/api/src/routes/health.rs`](../apps/api/src/routes/health.rs) for the current example using `HealthResponse` and `ReadyResponse` from `milestones-contracts`.
