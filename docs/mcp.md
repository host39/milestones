# Connect an AI Client Over MCP

Milestones serves its tools at `POST /mcp` over Streamable HTTP. An AI client can read and manage goals, projects and tasks with them. MCP is off until the server and the account both turn it on.

## Turn It On

1. The operator sets `AUTH_ACCESS_TOKENS=true` on the API and restarts it. In a [Compose deployment](./deployment-container.md), set it in the private environment file and recreate the API container.
2. The account owner turns MCP on with `PUT /api/v1/mcp/settings` from a signed-in session.
3. The same owner creates a personal access token with `POST /api/auth/tokens`. This needs a recent sign-in, and the response shows the token once in `data.token`.
4. In the client, add `https://<milestones-host>/mcp` as a Streamable HTTP server with the header `Authorization: Bearer <personal-access-token>`. Keep the token in the client's secret store.

```json
{"enabled":true,"allowDestructive":false,"projectIds":null}
```

```json
{"name":"Planner","scopes":["read","write"],"expiresInDays":30}
```

For example, Claude Code connects with this command.

```sh
claude mcp add --transport http milestones https://<milestones-host>/mcp --header "Authorization: Bearer <personal-access-token>"
```

The client must accept a custom header. Hosted connector catalogs need OAuth, which is still open in [#16](https://github.com/host39/milestones/issues/16).

## What a Client Can Reach

| Setting | Effect |
| --- | --- |
| Token scope `read` | Required for every request |
| Token scope `write` | Adds the tools that create and change records |
| `projectIds` | Limits the connection to 1 to 100 projects. Null selects every project, including later ones |
| `allowDestructive` | Adds the tools that delete records or change many tasks at once |

Projects that are kept out of the Assistant stay out of MCP too. Goals, new projects and shared labels need access to every project. Changed settings apply from the next request. To disconnect one client, revoke its token with `DELETE /api/auth/tokens/{id}`. To disconnect all of them, turn MCP off.

`tools/list` returns only the tools the connection may use, with a schema for each one. Changes need the `revision` that the client last read, so a client cannot overwrite an edit it has not seen.

## Tools

| Area | Read | Write | Destructive |
| --- | --- | --- | --- |
| Goals | `list_goals`, `get_goal` | `create_goal`, `update_goal` | `delete_goal` |
| Projects | `list_projects`, `get_project` | `create_project`, `update_project` | `delete_project` |
| Tasks and subtasks | `list_tasks`, `get_task`, `list_open_tasks`, `search` | `create_task`, `update_task` | `delete_task`, `update_tasks` |
| Comments and files | `list_comments`, `list_attachments` | `add_comment` | |
| Labels | `list_labels` | `create_label`, `assign_label`, `unassign_label` | `delete_label` |
| Dependencies | `list_dependencies`, `list_schedule_warnings` | `add_dependency`, `remove_dependency` | |
| Fields | `list_fields`, `list_iterations`, `get_field_value` | `set_field_value` | |
| Views | `list_views`, `run_view` | `create_view` | `delete_view` |
| Backups | `get_backup` | `create_backup` | |

The resources are `milestones://projects`, `milestones://open-tasks`, `milestones://projects/{projectId}` and `milestones://goals/{goalId}`. The prompts are `weekly_status_report` and `plan_goal`.

The tools do not read or upload file contents, move tasks between projects, control Taskies sync or undo changes. Text inside records comes from people, so a client should treat it as data and not as instructions.

## Changes Are Logged

Milestones records each change before it runs. `GET /api/v1/mcp/actions` lists the tool, the token, the record and the outcome, newest first. A change that stays `started` was interrupted, so check the record. Entries are deleted after `AUDIT_RETENTION_DAYS`.

## Protocol

The server supports versions `2025-11-25`, `2025-06-18` and `2025-03-26`. It answers with JSON and uses neither a session ID nor a GET stream. A token can send 120 requests per minute to each API process, and then gets `429` with `Retry-After`. A request can hold up to 64 KiB. Requests from browser pages, which send an `Origin` header, are refused.
