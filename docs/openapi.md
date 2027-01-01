# OpenAPI Documentation

The API uses [`utoipa`](https://docs.rs/utoipa) and [`utoipa-axum`](https://docs.rs/utoipa-axum) to generate an OpenAPI 3.1 document from route annotations and contract types.

## Viewing the Spec

Open these endpoints while the API is running locally.

- [OpenAPI JSON](http://localhost:3000/doc)
- [Swagger UI](http://localhost:3000/ui)

Both endpoints are public. The specification includes the RSAuth routes under `/api/auth` and `/api/admin`. Signed-in routes use the `bearerAuth` security scheme.

The API exposes these routes when it was built with the `docs` feature and `ENVIRONMENT=local`. Cargo enables `docs` in local builds by default. The homelab image builds with OIDC support and omits the documentation routes. The Swagger UI uses bundled assets and restricts scripts and requests to the API origin.

## Device Planning Routes

The unlocked device engine handles planning paths under `/api/v1`. Its nested routes check the project and immediate parent. The OpenAPI document lists the server endpoints for authentication and encrypted synchronization.

Filters accept up to 2,048 characters, 32 terms and 16 alternatives per term, with at most 64 values across the entire filter.

- `/goals` and `/projects` provide CRUD. Use `/goals/{goalId}/project-counts` for the three project status counts and `/projects/{projectId}/progress` or `/projects/{projectId}/weighted-progress` for project progress. `GET /planning/progress` lists the task counts and overdue open tasks of every active project in pages.
- `GET /goals` accepts `filter=goal:"Launch Plan"` for exact, case-sensitive titles.
- `GET /projects` applies the saved-view filter syntax to the results selected by `goalId`, `goalIds`, `unassigned` and `archived`. Use `goal:"Launch Plan"`, `has:goal` or `no:goal` for goal links. Use `is:open` for Open and In Progress or `is:done` for Completed. The `status:todo,inprogress,done` values correspond to Open, In Progress and Completed. The `start` and `due` fields accept dates such as `start:>=2028-01-01`, relative dates such as `due:<=@today+7d` using the UTC calendar day, and presence checks such as `has:start` and `no:due`. Project `due` refers to its end date.
- `/projects/{projectId}/tasks` provides task CRUD. A task's `/subtasks` collection provides leaf subtask CRUD. Its `/progress` endpoint counts immediate children.
- `/labels` provides shared and project-scoped label CRUD. Projects list both scopes at `/available-labels`. Tasks and subtasks list, add and remove labels at `/label-assignments`.
- `/dependencies` provides CRUD for directed edges between projects, tasks and subtasks. Both endpoints must be live and owned by the same caller.
- Goal, task and subtask attachment paths let a device list, rename or remove attachments. The device uploads and downloads encrypted bytes using the [server file routes](#encrypted-attachment-transfers).

For list filters, spaces join clauses with AND, commas join values within a field with OR, and a leading minus negates the entire clause. Quote names containing spaces or commas. Omit the expression or leave it blank to apply only the other list parameters. Unsupported and malformed expressions return `400`. The filtered total is independent of page size and offset.

Send the item's strong quoted `ETag` as `If-Match` for updates and deletions, including assignment removal and attachment rename or deletion. Creating a task requires its project's current `ETag`. Creating a subtask requires its parent task's current `ETag`. Missing, malformed and stale preconditions return `428`, `400` and `412` respectively. Read the parent again after changing its child membership or progress to get its current revision.

## Taskies linked edits

For a selected task’s accepted title, notes, completion, schedule or priority edit, `POST /api/v1/sync` returns the committed task in `accepted[].committed`. Its `kind`, `id` and `seq` match the acknowledgement. Its `data` and `updatedAt` have the same shape as a selected task read. Use this snapshot and sequence as the next edit’s base. The task stays out of the paged `pull` array.

If a response is lost or the snapshot is absent, read the selected task by `taskId` before making another edit. Rejected edits have no committed task.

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
- `GET /api/v1/invitations` lists pending invitations, oldest first. An account can receive up to 32 at a time (`422`, `TOO_MANY_INVITATIONS`).
- Encrypted devices read `GET /api/v1/sealed/invitations` separately from `GET /api/v1/sealed/spaces`. Each invitation can include a separately encrypted title of at most 960 base64url bytes. A missing or unreadable title uses a generic label and the invitation can still be declined. Direct encrypted invitations have the same limit of 20 in 10 minutes as account lookups. The server withholds planning records until acceptance.
- Send `?accountHistory=<uuid>` with file uploads, role changes, self-leave, and invitation replies. Use the caller’s private history from `GET /api/v1/sealed/spaces`. The member DELETE route accepts only the caller’s account ID.
- Submit `sharing` with `POST /api/v1/sealed/changes` or `POST /api/v1/sealed/restore` to place or end spaces, invite or remove members, and commit matching RSAuth group changes with the sealed records. The space, RSAuth group, and goal or project share the same ID. Put the caller’s private history in `sharing.accountHistory` and each written space’s history in its records. The response lists the saved positions in `data.spaces`. On `409 SEALED_HISTORY_CHANGED`, reload and review the restored records before editing again.
- `GET /api/v1/shared` lists the goals and projects shared with the account, with the owner and the role.
- Without access, every route answers `404`, as if the goal or project did not exist.

An owner sees separate rows for direct project access and access through a goal. To remove an inherited role, delete the membership on the goal. This removes that grant from every project in the goal. Direct grants stay in place. Other members see each person once with their highest role.

Task filters, including those in saved views, treat goals the caller cannot read as absent. At `/available-labels`, owners and editors can choose from all shared labels and the project's own labels. Viewers see just the labels in use on this project's tasks and subtasks. See the [limits on encrypted sharing](./encryption.md).

The `/api/v1/changes` cursor includes all activity in each account sharing work with you and the number of open invitations. A change to a private item can move the cursor. The cursor reveals activity without identifying the affected item or its contents.

`DELETE /api/v1/projects/{projectId}/tasks/{taskId}/comments/{commentId}` lets the project owner delete a comment or its author delete it while they still have edit access. Comments have no revisions. This route needs no `If-Match` header and returns `204` on success.

`PUT` on a task's or subtask's `/assignees` route replaces the people assigned to it, up to 10 of the project's members. A person who leaves or is removed loses the assignments in that project.

Filters find the people on a task with `assignee:<username>`, `assignee:@me`, `has:assignee` and `no:assignee`. A saved view with `assignee:@me` shows each person their own tasks. A table can be grouped by `assignee` and a board can have a swimlane for each person. `GET /api/v1/planning/open-tasks?assignedToMe=true` lists the open tasks assigned to the caller, or with an open subtask that is.

### Notifications

The device shows an account when someone else assigns it to a task, mentions it in a comment or description, or comments on a task assigned to it. A mention is `@` followed by the username. A person only hears about projects they can open and never about their own work. An invitation is not a notification and stays at `/invitations` until it is answered.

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

A second request of the same kind for an account waits when the server has capacity. Further requests can return `429`.

| Operation | Shared capacity |
| --- | --- |
| Apply a staged sealed restore or large edit | Two accounts |
| Run a planning job for an account that permits server access | One hosted job |
| Send an assistant prompt | Eight prompts |

The restore route stages up to 16 accounts in private temporary files. The server processes the request after the complete body arrives and rechecks write access before saving. Backup archives are created and read by the device.

## Encrypted attachment transfers

Upload the RSAuth-sealed bytes to `POST /api/v1/sealed/spaces/{spaceId}/files` as `application/octet-stream` with the caller’s `accountHistory`. A successful upload returns a file ID. A sealed attachment record must reference that ID before the pending file becomes a live attachment.

Read the encrypted bytes from `GET /api/v1/sealed/files/{fileId}`. Access follows the record that references the file. The device decrypts it and handles its name and preview. The server returns `503` when [storage is disabled](./env.md#attachment-storage).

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
