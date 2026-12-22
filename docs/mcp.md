# Connect an AI Client Over MCP

Milestones serves its tools at `POST /mcp` over Streamable HTTP. An AI client can read and manage goals, projects and tasks with them. MCP is off until the server and the account both turn it on.

## Turn It On

1. The operator sets `AUTH_ACCESS_TOKENS=true` on the API and restarts it. In a [Compose deployment](./deployment-container.md), set it in the private environment file and recreate the API container.
2. For sign-in from the client, the operator also sets `WEB_ORIGIN` to the HTTPS origin of the web app.
3. The account owner connects a client in one of the two ways below.

### Sign In From the Client

Use this for clients that support OAuth, such as hosted connectors. Milestones must be reachable from the client.

1. Sign in to Milestones in the browser. If you signed in a while ago, sign out and in again, because connecting an app needs a recent sign-in.
2. In the client, add `https://<milestones-host>/mcp`. Leave the client ID and secret empty.
3. The client opens a Milestones page that names the app and where the access goes. Choose whether it may change items, then allow it. This also turns MCP on for the account.

```sh
claude mcp add --transport http milestones https://<milestones-host>/mcp
```

The connection is a personal access token named after the client with `(MCP)` at the end. It lasts 30 days, or less if the server limits tokens to a shorter time, and then the client asks you to sign in again.

### Use a Personal Access Token

Use this for clients that accept a custom header.

1. In the web app, open Settings, then Connected AI Apps, and turn on Let AI Apps Connect. The same setting is `PUT /api/v1/mcp/settings`.
2. Create a personal access token with `POST /api/auth/tokens`. The web app cannot do this, because its scripts never receive a token. It needs a recent sign-in, and the response shows the token once in `data.token`.
3. In the client, add `https://<milestones-host>/mcp` as a Streamable HTTP server with the header `Authorization: Bearer <personal-access-token>`. Keep the token in the client's secret store.

```json
{"enabled":true,"allowDestructive":false,"projectIds":null}
```

```json
{"name":"Planner","scopes":["read","write"],"expiresInDays":30}
```

```sh
claude mcp add --transport http milestones https://<milestones-host>/mcp --header "Authorization: Bearer <personal-access-token>"
```

## What a Client Can Reach

| Setting | Effect |
| --- | --- |
| Token scope `read` | Required for every request |
| Token scope `write` | Adds the tools that create and change records |
| `projectIds` | Limits the connection to 1 to 100 projects. Null selects every project, including later ones |
| `allowDestructive` | Adds the tools that delete records or change many tasks at once |

Projects that are kept out of the Assistant stay out of MCP too. Goals, new projects and shared labels need access to every project. Changed settings apply from the next request. Connected AI Apps in Settings changes all of this, except the scopes of a token. To disconnect one client, select Disconnect there or revoke its token with `DELETE /api/auth/tokens/{id}`. To disconnect all of them, turn MCP off.

`tools/list` returns only the tools the connection may use, with a schema for each one. Changes need the `revision` that the client last read, so a client cannot overwrite an edit it has not seen.

## Tools

| Area | Read | Write | Destructive |
| --- | --- | --- | --- |
| Goals | `list_goals`, `get_goal` | `create_goal`, `update_goal` | `delete_goal` |
| Projects | `list_projects`, `get_project` | `create_project`, `copy_project`, `update_project` | `delete_project` |
| Tasks and subtasks | `list_tasks`, `get_task`, `list_open_tasks`, `search` | `create_task`, `update_task`, `move_task` | `delete_task`, `update_tasks` |
| Comments and files | `list_comments`, `list_attachments` | `add_comment` | |
| Labels | `list_labels` | `create_label`, `assign_label`, `unassign_label` | `delete_label` |
| Dependencies | `list_dependencies`, `list_schedule_warnings` | `add_dependency`, `remove_dependency` | |
| Fields | `list_fields`, `list_iterations`, `get_field_value` | `set_field_value` | |
| Views | `list_views`, `run_view` | `create_view` | `delete_view` |
| Backups | `get_backup` | `create_backup` | |

The resources are `milestones://projects`, `milestones://open-tasks`, `milestones://projects/{projectId}` and `milestones://goals/{goalId}`. The prompts are `weekly_status_report` and `plan_goal`.

`copy_project` turns any project into a template: the new project gets its description, README, custom fields, views and labels, and on request its tasks and subtasks (at most 500) as new work without dates or people. `move_task` takes the subtasks, comments, files, dependencies and shared labels along. Labels and custom values of the first project are removed.

The tools do not read or upload file contents, control Taskies sync or undo changes. Text inside records comes from people, so a client should treat it as data and not as instructions.

## Changes Are Logged

Milestones records each change before it runs. Connected AI Apps shows them under Recent Changes, and `GET /api/v1/mcp/actions` lists the tool, the token, the record and the outcome, newest first. A change that stays `started` was interrupted, so check the record. Entries are deleted after `AUDIT_RETENTION_DAYS`.

## Protocol

The server supports versions `2025-11-25`, `2025-06-18` and `2025-03-26`. It answers with JSON and uses neither a session ID nor a GET stream. A token can send 120 requests per minute to each API process, and then gets `429` with `Retry-After`. A request can hold up to 64 KiB. Requests from browser pages, which send an `Origin` header, are refused.

Sign-in follows the MCP authorization specification.

| Path | Purpose |
| --- | --- |
| `/.well-known/oauth-protected-resource/mcp` | Names the authorization server. A `401` from `/mcp` points here |
| `/.well-known/oauth-authorization-server` | Lists the endpoints below |
| `/oauth/register` | Registers a public client. The server stores nothing, because the client ID holds the registration |
| `/oauth/authorize` | Shows the consent page for the web session of the browser |
| `/oauth/token` | Exchanges a code for the access token. A code works once, within 60 seconds, and needs PKCE with S256 |

Redirect addresses need HTTPS, or HTTP on a loopback address with any port. There are no refresh tokens. Codes live in the memory of one API process, so several processes need sticky routing for `/oauth/authorize` and `/oauth/token`.
