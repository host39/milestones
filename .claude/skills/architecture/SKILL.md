---
name: architecture
description: DDD layer boundaries and dependency direction for this workspace. Use when adding crates or packages, wiring dependencies across layers, reviewing architecture, or unsure where code belongs (core vs database vs contracts vs middleware vs apps).
paths:
  - "packages/**"
  - "apps/**"
---

# Architecture

## When to Use

- Adding or moving code between crates
- Reviewing dependency direction or boundaries
- Unsure whether logic belongs in core, database, contracts, middleware, or an app

Dependencies point inward: adapters depend on the domain, never the reverse. See [docs/adr/001-domain-driven-design.md](../../../docs/adr/001-domain-driven-design.md).

## Layers

| Crate / package | Contains | Must NOT depend on |
| --- | --- | --- |
| `packages/core` (`milestones-core`) | Entities, services, repository traits (ports), `DomainError`, shared types | `axum`, `sqlx`, `utoipa`, `tower*`, `hyper`, database, contracts, middleware, logger, apps |
| `packages/database` (`milestones-database`) | Postgres pool, env parsing, migrations, seed, sqlx repositories | apps, middleware, `axum`, `utoipa` |
| `packages/contracts` (`milestones-contracts` + `@milestones/contracts`) | Request/response DTOs, OpenAPI schemas, TS bindings, Zod schemas | database, apps, `axum`, `sqlx` |
| `packages/middleware` (`milestones-middleware`) | CORS, auth guard, error handler, request id, request logger, `JsonBody` | database, `sqlx` |
| `packages/backup` (`milestones-backup`) | The backup archive and its age encryption, shared by the server and a device with an encrypted account | database, `axum`, `sqlx`, `tokio`, apps |
| `packages/planning` (`milestones-planning`) | The planning routes over core services, shared by the server and a device with an encrypted account ([ADR-006](../../../docs/adr/006-end-to-end-encryption.md)) | database, `rsauth`, `sqlx`, `tokio`, apps |
| `packages/device` (`milestones-device`) | The core ports over records in memory, for an unlocked encrypted account | database, `rsauth`, `sqlx`, `tokio`, apps |
| `packages/client` (`milestones-client`) | Keys, synchronization, sharing and files of an unlocked encrypted account; the app brings the transport | database, `sqlx`, `tokio`, `reqwest`, apps |
| `packages/logger` (`milestones-logger`) | tracing subscriber setup | database, `sqlx` |
| `apps/api` (`milestones-api`) | Composition root, server-only OpenAPI routes, entrypoints | (may use every crate above) |
| `apps/web` (`@milestones/web`) | API clients, pages, components | Server internals. Use HTTP and `@milestones/contracts` for product DTOs. See [ADR-005](../../../docs/adr/005-authentication-with-rsauth.md) for provider DTOs. |

`boundaries.config.mjs` encodes these rules; `pnpm boundaries` checks them against `cargo metadata`. Read each rule's `comment` when unsure.

Before you add a dependency to core or a domain crate, read [domain-driven design](https://github.com/atb00ker/dotmcp/blob/main/development/skills/domain-driven-design/SKILL.md). `pnpm boundaries` refuses any crate that is missing from the `only` list of its `approved-only` rule, and the owner approves additions.

## Logging Port

Every crate logs through the `tracing` macros (the facade); only `milestones-logger` installs a subscriber. Core may use `tracing` but never `tracing-subscriber` or the logger crate.

## Error Handling

```rust
// BAD: build an HTTP response in a handler for a domain failure
return (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response();

// GOOD: fail in the service; HttpError maps DomainError to status + body
return Err(DomainError::not_found("Widget", id.to_string()));
```

Infrastructure failures use `DomainError::internal("<dotted.key>", error)` and become `500` with a generic message. HTTP envelopes: `/api-response-patterns`. Log keys: `structured-logging` rule.

## Composition Root

`apps/api/src/helpers/bootstrap.rs` (`ApiContext::create`) parses config, installs the logger, creates the pool, and calls `create_app`. Services and repositories are built there or in `create_app`, stored in `AppState`, and read by handlers via `State<AppState>`. Route handlers never construct repositories or pools.

## Verification

```bash
pnpm boundaries
```
