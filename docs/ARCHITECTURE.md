# Milestones: Architecture

These are engineering choices made while building the [idea](./IDEA.md), recorded here as the code stands. The [package map](../README.md#package-map) lists paths, the [ADRs](./adr) hold decisions in full, and the [boundary rules](../boundaries.config.mjs) enforce dependency direction.

## Priorities

1. **No lost or leaked work.** Edits check revisions, deletions cascade as a whole and each account sees only its own and shared records.
2. **One set of rules.** The server and an unlocked device answer alike.
3. **Each app stands alone.** Integrations are optional.
4. **Fast and simple.** The idea asks for speed, and the hierarchy stops at subtasks.

## Constraints

[Architecture rules](../.claude/skills/code-quality/ARCHITECTURE.md), [platform scope](../.claude/skills/ship-change/PLATFORMS.md) and the [security policy](../SECURITY.md). RSAuth provides all cryptography and sign-in.

## Context

People use the browser, the Linux app (the shell also targets Windows and macOS) or the Android app against their own server. The API uses PostgreSQL, a local attachment folder and, as configured, an AI provider and RSAuth's sign-in services. AI clients reach it over `POST /mcp` or through `milestones-mcp` on their computer ([MCP](./mcp.md)). Taskies devices link the two apps through both APIs. The [threat model](./security/threat-model.md) lists trust boundaries.

## Domain Model

The [data model](./product/data-model.md) defines goals, projects, tasks, subtasks, labels, dependencies, attachments and their lifecycle. Records have an owner, a UUIDv7, a revision and a tombstone. A change to a child's membership or completion updates its immediate parent in the same transaction. Sharing is per goal or project ([sharing](./openapi.md#sharing)).

## Apps and Packages

| App | Purpose and why it is separate | Workspace dependencies |
| --- | --- | --- |
| `apps/api` | axum server, composition root, jobs, `/mcp`, provider calls, serves the web app | backup, contracts, core, database, device, logger, middleware, planning, tools, RSAuth |
| `apps/web` | React UI for the browser and shells | contracts, wasm |
| `apps/dca` | Desktop shell that opens the person's server | native |
| `apps/apk` | Android shell with its own encryption bridge and key storage | native, client, contracts |
| `apps/dmg`, `apps/exe` | macOS and Windows package settings for `dca`, no code | none |
| `apps/mcp` | Local MCP program started by an AI client | client, contracts, core, tools, RSAuth |

| Package | Purpose and why it is separate | Workspace dependencies |
| --- | --- | --- |
| `core` | Entities, services and ports, free of infrastructure | none |
| `contracts` | API shapes in Rust, TypeScript and Zod | none |
| `database` | SQL, migrations, repositories | core, logger, RSAuth |
| `device` | The same ports over records in memory | core, middleware, planning |
| `planning` | Planning routes run by server and unlocked device | contracts, core, middleware |
| `client` | Keys, sync, sharing and files of an unlocked encrypted account | backup, contracts, core, device, middleware, planning, RSAuth |
| `wasm` | Browser build of the client | client, contracts, RSAuth |
| `backup` | Backup archive on server and device | contracts, core |
| `tools` | MCP protocol and tools for `/mcp` and the local program | core |
| `middleware` | Auth guard, error mapping, request concerns | contracts, core, RSAuth |
| `logger` | Tracing subscriber | core |
| `native` | Shared Tauri setup, in its own Cargo workspace | none |

## Data

- An account without encryption has readable rows in PostgreSQL. Encryption is a switch for the whole account, off by default. An encrypted account has only sealed records, and database triggers refuse readable rows ([server data](./server-data.md)).
- Encrypted devices read each space from its last position and send an edit with expected versions. A stale version rolls back the edit and the device repeats it ([ADR-006](./adr/006-end-to-end-encryption.md)).
- Attachment files live on local disk. Reconciliation removes abandoned and tombstoned files.
- [Backups and account exports](./deployment-container.md#account-exports) cover restore.
- Planned in #401, every account uses one encrypted format and one planning engine, and each person chooses whether the server can open it.

## Interfaces

- JSON API with shared contracts and envelopes ([contracts](./adr/004-contracts-and-type-sharing.md), [OpenAPI](./openapi.md)). A change stream tells clients to read again.
- Sign-in and accounts come from RSAuth ([ADR-005](./adr/005-authentication-with-rsauth.md)).
- MCP over Streamable HTTP and stdio. Encrypted accounts use only the local program, and the Taskies link is off for them ([ADR-007](./adr/007-ai-apps-and-taskies-for-encrypted-accounts.md)).

## Shared Concerns

- **Security and privacy.** Ownership and role checks in services, [encryption](./encryption.md), and `pnpm check:egress` for outbound hosts.
- **Logs and errors.** `tracing` with dotted keys. `DomainError` maps to HTTP in middleware.
- **Tests.** Rust and TypeScript tests, PostgreSQL tests, the planning tests repeated with encrypted devices, Bruno, Playwright with axe on main screens.
- **Accessibility.** Keyboard shortcuts, a high contrast theme and 44 px touch targets ([workspace UI](./workspace-ui.md)).

## Deployment

One scratch image runs a non-root binary that serves the web app and API, with PostgreSQL and attachments on separate volumes behind HTTPS ([deployment](./deployment-container.md)). Native packages are built by GitHub Actions and attached to releases.

## Decisions

Checked against the repository on 2026-12-29. Versions and support status were not checked on the web.

| No. | Choice and reason | Rejected | Record |
| --- | --- | --- | --- |
| 1 | Layered core with ports | See record | [ADR-001](./adr/001-domain-driven-design.md) |
| 2 | Rust, axum, sqlx and PostgreSQL | See record | [ADR-003](./adr/003-rust-backend-stack.md) |
| 3 | RSAuth for accounts, so no sign-in code of its own | See record | [ADR-005](./adr/005-authentication-with-rsauth.md) |
| 4 | Same routes and services on server and device | Rules rewritten in TypeScript, column encryption with server-side queries | [ADR-006](./adr/006-end-to-end-encryption.md) |
| 5 | Local MCP program for encrypted accounts | Tools in the desktop app | [ADR-007](./adr/007-ai-apps-and-taskies-for-encrypted-accounts.md) |

## Risks

- Two repository sets must keep answering alike, which the repeated tests guard.
- Real phones, hosted AI apps and packaged desktop apps need tests outside CI (#404).
- Losing every way to unlock an encrypted account loses its data.
