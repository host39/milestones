# Connect a Remote MCP Client

Milestones serves read-only tools at `POST /mcp` over Streamable HTTP. Use a client that accepts a custom bearer header for a remote MCP server. The first release uses RSAuth personal access tokens and a deployment-level project allowlist.

## Enable the Endpoint

1. Copy the UUID of each project to expose from its Milestones URL or the project API. Set `MCP_PROJECT_IDS` to the comma-separated UUIDs and set `AUTH_ACCESS_TOKENS=true` on the API. Restart it to apply the settings.
2. As the account that owns those projects, use a recent RSAuth sign-in session to send `POST /api/auth/tokens` with the body below. If the deployment requires step-up authentication, finish it before creating the token. The response displays the token once in `data.token`.
3. Configure the client with `https://<milestones-host>/mcp`, the Streamable HTTP transport, and the header `Authorization: Bearer <personal-access-token>`. Store the bearer value in the client's secret store.

```json
{"name":"Milestones MCP","scopes":["read"],"expiresInDays":30}
```

For a [homelab Compose deployment](./deployment-container.md), add these values to the private Compose environment file and recreate the API container.

```dotenv
AUTH_ACCESS_TOKENS=true
MCP_PROJECT_IDS=018d0000-0000-7000-8000-000000000001
```

The account must own the project even if its UUID is on the server allowlist. Remove a project from that list or clear the setting and restart to remove project access. Revoke a personal access token immediately with `DELETE /api/auth/tokens/{id}` using a signed-in session. `GET /api/auth/tokens` lists the ID, expiry, and most recent use.

## Client Behavior

A connection initializes with its supported MCP protocol version, sends `notifications/initialized`, and calls `tools/list`. Requests accept `application/json, text/event-stream`. Milestones answers with JSON and uses neither a session ID nor a GET stream. Supported versions are `2025-11-25`, `2025-06-18`, and `2025-03-26`.

The tools read an allowed project's status, progress, overdue count, saved-view metadata, and selected tasks or subtasks. Tool calls use explicit project UUIDs. Tool output can contain user-written planning text and should be treated as data by the client.

This connection requires a client that supports configured headers. The OAuth setup flow for hosted connector catalogs remains a follow-up.
