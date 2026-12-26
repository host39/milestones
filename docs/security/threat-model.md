# Milestones Threat Model

The web app and Android client use one device planning engine and a PostgreSQL API for encrypted storage and sync. RSAuth handles sign-in, administration and vault access. The API checks record scope and sharing permissions when reading or writing sealed data.

Use the [security policy](../../SECURITY.md) to report concerns privately. Update this model when a change introduces an entry point, changes who can read or write data, or implements a control. The [security baseline][6] tracks verification against OWASP ASVS Level 2.

## Assets and Actors

- **Users** own goals, projects, tasks, attachments, history, settings and backups. Collaborators see only the goals and projects shared with them. Treat anonymous callers and other accounts as untrusted.
- **Activity metadata** reaches collaborators through the [planning cursor](../openapi.md#sharing). Private changes in the owner's account can advance the cursor. It carries no record names, IDs or content.
- **Operators** control the host, network, database, storage, logs and recovery copies. They protect service availability, credentials and encryption keys. By default, authorized server jobs can open an account’s vault. Operators also control the web client they deliver to browsers.
- **Delegated clients** include Taskies devices, MCP clients and the assistant. Each may act only within a user's grant. External identity providers, Habits and AI providers have separate operators and data policies.
- **Maintainers and CI** build and distribute software. Protect source integrity, release credentials and artifacts from untrusted contributions and dependencies.

## Entry Points and Trust Boundaries

| Entry point | Where trust changes |
| --- | --- |
| Web app and native clients | Browser and Tauri webviews handle local data. The native bridge crosses into OS permissions and storage. A future account cache must also isolate servers and users on the same device. |
| HTTP API | Clients reach the server directly or through an operator's proxy or gateway. Public routes include `/`, `/health`, `/health/ready`, `/doc` and `/ui`. RSAuth handles setup and OPAQUE sign-in under `/api/auth`, verifies bearer sessions for protected account and planning requests and enforces administrator access under `/api/admin`. |
| API documentation | The API serves the OpenAPI document and bundled Swagger UI assets from the same origin. Chromium loaded the explorer and rendered the RSAuth routes using only that origin. [OpenAPI documentation](../openapi.md) |
| Database and files | The API connects to PostgreSQL with verified TLS by default outside local development. Startup applies pending migrations by default. Operators can use `AUTO_MIGRATE=false` with a separate migration role. Startup requires a reachable database with the RSAuth schema in place. Optional [attachment storage](../env.md#attachment-storage) holds private files in a locked Unix directory bound to the PostgreSQL installation identity. |
| Backups | An account export leaves server control. Every imported archive crosses back into trusted storage, even when produced by Milestones. Operators also manage separate database and file backups. |
| Sign-in and integrations | OIDC responses, proxy identity headers, linked records and provider responses cross administrative boundaries. Taskies devices will run sync. Milestones clients will read Habits summaries. |
| MCP server and assistant | Consented Assistant contexts and the MCP tools use the same services as the REST API. Providers receive only the fields listed in the consent notice. For an encrypted account the device makes that summary, and the server passes it on without storing it. The server never dispatches provider output as a tool call. An MCP client needs a scoped token and an account that turned MCP on, and reaches only the projects that account selected. |
| Builds and deployment | Source and dependencies enter CI. Artifacts move to self-hosted servers and devices. The [container](../deployment-container.md) serves the API and bundled web app over HTTP behind a TLS-terminating reverse proxy. |

## Threats and Mitigations

**Partial** means the named control exists and work remains. **Planned** means the control is a requirement for a future feature. The linked issues track the remaining work.

### Accounts and Clients

| Threat | Mitigation | Status and tracking |
| --- | --- | --- |
| Development settings expose account data | [API configuration](../env.md) requires RSAuth in every environment. The PostgreSQL API guards account and planning routes with provider sessions. | Implemented [#5][5] |
| Repeated sign-in, reset or token requests disrupt access | RSAuth limits failed sign-in attempts by account and IP address. Verify coverage for recovery and token requests and add security audit events. | Partial [#32][32], [#34][34] |
| Stolen sessions or credentials retain access | RSAuth sessions expire and can be revoked. The provider stores only hashes of bearer tokens. The browser API uses Secure, HttpOnly, SameSite=Lax cookies and checks the exact configured origin and CSRF header on writes. Hash and scope personal access tokens and display them only at creation. | Partial [#5][5], [#6][6] |
| External sign-in associates the wrong account | RSAuth uses OIDC authorization code flow with PKCE and binds the identity to the issuer and subject. Browser forward auth accepts identity only from configured socket peers and defaults to off. The [Caddy example](../deployment-container.md#run-caddy-and-authelia-with-compose) obtains the identity from Authelia for the browser session exchange. | Partial [#18][18] |
| One account sees or changes another's work | The PostgreSQL API checks the owner and full parent path for planning objects and downloads. Protected planning responses are private and non-cacheable. Verify future membership and delegated scope on bulk operations and live streams. | Partial [#5][5], [#19][19] |
| Stale field confirmations remove or convert task values | An owner-scoped impact read returns the live task count and the task IDs and revisions for eligible conversions. Deletion checks the field revision and live count under the project lock and preserves saved-view checks. Conversion verifies every captured task revision before changing values in the same transaction. | Implemented [#10](https://github.com/host39/milestones/issues/10) |
| Web content or an old cache exposes private data | The API supports configured CORS origins. Restrict origins, enforce security headers, sanitise Markdown and isolate cached data by server and account. Clear private caches on sign-out. | Partial [#6][6], [#8][8] |
| Untrusted documentation assets affect visitors | The API serves bundled Swagger UI assets, disables remote validation and sets a Content Security Policy (CSP) that restricts scripts and network connections to the API origin. | Implemented [#6][6] |
| Device access exposes credentials or privileged commands | Tauri shells already restrict capabilities and set a CSP. Use Android Keystore and equivalent platform secret stores, validate bridge inputs and app links, and use the system browser for sign-in. | Partial [#6][6], [#15][15], [#18][18] |

### Storage and Recovery

| Threat | Mitigation | Status and tracking |
| --- | --- | --- |
| Database or file access exposes private data at rest | Local attachment files use owner-only permissions and a dedicated, locked directory anchored to an open handle. Reconciliation requires a confirmed tombstone before deleting published files. Operators must restrict database roles and encrypt volumes and recovery copies. Store encryption keys separately from protected data. | Partial [#6][6], [#36][36] |
| A server or database reader reads or alters private records | Every account uses sealed records and file ciphertext. Each record is bound to its space, kind, ID and version. Authorized server jobs may open a key from the default RSAuth server slot. Choosing **Only my devices can open it** removes that slot and rotates the keys. The server refuses plaintext and replaced keys on writes. Devices verify vault and sharing state. Operators can serve a changed web app, withhold records, and see kinds, sizes, times and who shares. See [Data on the Server](../server-data.md) and [ADR-006](../adr/006-end-to-end-encryption.md). | Implemented [#401](https://github.com/host39/milestones/issues/401) |
| A member of an encrypted space exceeds their role | The server limits each role to kinds of records. Only the owner can write the sealed `project` record, which holds the title and settings. Editors can update the separate `progress` record as work changes. A device refuses records in a shared space that do not belong to it. Removing goal access can leave direct project access intact. When the last grant ends, the owner’s device removes the app membership and changes the group key in separate requests. An interruption can require a retry. Previously read copies can remain. See [Sharing](../adr/006-end-to-end-encryption.md#sharing). | Partial [#293](https://github.com/host39/milestones/issues/293) |
| Integration secrets leak through storage or output | Encrypt provider keys and OIDC secrets with a separately configured key. Exclude secrets from logs, exports, tool results and API responses. Keep linked-app sessions on devices. | Planned [#6][6], [#14][14], [#17][17] |
| Malformed requests or uploads damage data or exhaust resources | Devices upload sealed file bytes with a per-file limit. The server authorizes downloads and serves the ciphertext with `X-Content-Type-Options: nosniff`. Operators can set a per-user quota. | Partial [#5][5], [#6][6] |
| Exports disclose data or restores corrupt existing work | Restrict downloads to the owner and warn about plaintext archives. The owner can protect an [account export](../deployment-container.md#account-exports) with a password. The importer checks the format, paths, expanded size and checksums. Replacement requires confirmation. Planning changes commit in one transaction. If the connection drops, check the workspace before retrying. | Partial [#13][13], [#281](https://github.com/host39/milestones/issues/281) |
| Changes go unattributed or logs expose personal data | The request logger records route templates or `unmatched` and omits query strings. Keep item history separate from an append-only security audit log. Record actor, time and outcome for sign-in, session, access and backup events. Restrict audit access to administrators, redact sensitive fields and enforce retention. | Partial [#31][31], [#34][34] |

### Integrations and Distribution

| Threat | Mitigation | Status and tracking |
| --- | --- | --- |
| Sync overwrites changes or duplicates completions | Verify link scope, revisions and replay handling. Preserve deletion markers and count each occurrence once. Leave linked habit history in Habits. | Planned [#14][14], [#26][26] |
| Provider requests reach unintended destinations | Use a shared HTTP client with TLS verification, destination and redirect checks, timeouts and response limits. Require explicit operator approval for private network destinations. | Planned [#6][6], [#17][17], [#18][18] |
| An MCP client exceeds the user's grant | Keep MCP off by default for the server and for each account. Require scoped tokens, limit calls per token, check the account and the selected projects in each tool, offer destructive tools only when the account allows them, and log every change before it runs. | Implemented in the [MCP server](../mcp.md) |
| The local connector gives an AI app more of an account than the person chose, or a server makes it send content in the clear | Grant read access only until the person chooses more on the command line. Keep local grants, keys and recorded vault state in the system secret store. Require RSAuth to prove the vault and key, refuse plaintext planning responses, and withhold records when the device cannot verify the account. | Implemented in the [local program](../mcp.md#ai-clients-on-your-computer) |
| A page or app tricks a person into connecting it over OAuth | Show the client name as a claim and the redirect host as the destination. Accept approval only from a form on the web origin with a recent sign-in. Forbid framing. Match redirects exactly, require PKCE, and use each code once within 60 seconds. Revoke the token when its code is misused or never collected. | Implemented in the [MCP server](../mcp.md) |
| Model input causes unwanted edits or provider disclosure | Treat task content and attachments as untrusted data. Explain provider sharing, honour project exclusions, preview changes, require confirmation for destructive or bulk actions and support undo. | Planned [#16][16], [#17][17] |
| A compromised build or runtime affects users | The [API image](../../apps/api/Dockerfile) runs as a non-root user and [CI](../../.github/workflows/code-quality.yml) pins actions by commit. Add dependency and static analysis gates, isolate signing credentials, generate a software bill of materials and sign releases. | Partial [#6][6], [#15][15], [#36][36] |

[5]: https://github.com/host39/milestones/issues/5
[6]: https://github.com/host39/milestones/issues/6
[8]: https://github.com/host39/milestones/issues/8
[13]: https://github.com/host39/milestones/issues/13
[14]: https://github.com/host39/milestones/issues/14
[15]: https://github.com/host39/milestones/issues/15
[16]: https://github.com/host39/milestones/issues/16
[17]: https://github.com/host39/milestones/issues/17
[18]: https://github.com/host39/milestones/issues/18
[19]: https://github.com/host39/milestones/issues/19
[26]: https://github.com/host39/milestones/issues/26
[31]: https://github.com/host39/milestones/issues/31
[32]: https://github.com/host39/milestones/issues/32
[34]: https://github.com/host39/milestones/issues/34
[36]: https://github.com/host39/milestones/issues/36
