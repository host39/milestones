# CLAUDE.md

Before starting a substantial task, check the current [DotMCP development working agreement](https://github.com/atb00ker/dotmcp/blob/main/development/CLAUDE.md) and its linked rules and skills on the default branch. Follow the guidance relevant to the task alongside the user’s latest instructions and this repository’s instructions. If DotMCP is unavailable, use the owner’s reviewed brief and local guidance, and report the access limitation.

Start with the [DotMCP development working agreement](https://github.com/atb00ker/dotmcp/blob/main/development/CLAUDE.md) and follow the linked guidance for the current task. If access is unavailable, use the owner's reviewed brief and the local instructions below.

Milestones uses an axum API and one Rsbuild/React workspace across the browser and the Tauri 2 desktop, Android, and iOS shells. The initial workspace uses local sample data. The API exposes health checks.

## Commands

Run these yourself from the repo root to verify work:

| Command | Checks |
| --- | --- |
| `make lint` | rustfmt, Clippy (`-D warnings`), Rust import paths, Biome, markdownlint |
| `make type-check` | `cargo check` (all targets, all features) + `tsc` |
| `make test` | `cargo test --workspace` + TypeScript tests |
| `make boundaries` | Crate dependency rules in `boundaries.config.mjs` |
| `make contracts` | Regenerates `packages/contracts/ts/generated/` after contract changes |
| `make check` | format + lint + type-check + test + boundaries |
| `make test-db` | Tests marked `#[ignore]` that need Postgres |
| `make test-bruno` | Bruno API tests (needs Postgres; starts the API when it is not running) |
| `make native-check` | rustfmt, Clippy, tests of the Tauri apps and `packages/native` (needs WebKitGTK; `apps/dap/README.md`) |
| `make desktop` / `make apk` | Build the Linux `.deb` and AppImage / the Android debug APK |

Run `make check` before considering work done. If a check needs infrastructure that is not running (Postgres for `test-db` / `test-bruno`), say so instead of skipping it silently.

**User-only** (these start Docker, change the database, or delete data): give the user the command instead of running it.

| Command | Purpose |
| --- | --- |
| `make setup` | Install, copy env, start Postgres, migrate, seed |
| `make dev` / `make dev-api` | Start Postgres and run the apps |
| `make migrate` | Apply migrations + readonly role grants |
| `make seed` | Apply local SQL seed (`packages/database/seed/local/`) |
| `make clean` | Remove build output, dependencies, and the database volume |

After bumping `@biomejs/biome` in the catalog, run `pnpm biome migrate --write` if Biome reports deprecated configuration fields. Keep the local `$schema` path (`node_modules/@biomejs/biome/configuration_schema.json`) in `biome.json` files.

## Package Map

| Path | Role |
| --- | --- |
| `apps/api` | axum HTTP adapter: composition root (`helpers/bootstrap.rs`), OpenAPI routes, `server` binary for HTTP, setup and migrations |
| `apps/web` | Rsbuild + React Router SPA; the UI every Tauri app loads |
| `apps/dap` | Tauri 2 shell for Linux, Windows, macOS: config, capabilities, icons, and `src/` at the folder root (no `src-tauri`) |
| `apps/apk` | Tauri 2 shell for Android; `tauri android init` writes `gen/android` on the first `make apk` |
| `apps/ios` | Tauri 2 shell for iOS (builds only on macOS; CI checks that it compiles) |
| `packages/native` | Shared Rust for the Tauri shells (commands, setup); root of their own Cargo workspace, checked with `make native-check` |
| `packages/core` | Domain entities, services, repository traits (ports), `DomainError` |
| `packages/database` | Postgres pool, env parsing, sqlx migrations, seed, repository implementations, `migrate` and `seed` binaries |
| `packages/tools` | MCP tools, resources and prompts on core services, limited to an account's grant (`docs/mcp.md`); no transport or storage |
| `packages/contracts` | Shared DTOs: Rust structs (source of truth, OpenAPI schemas) + generated TS types + Zod schemas |
| `packages/middleware` | CORS, auth guard (real authentication comes from rsauth: [ADR-005](./docs/adr/005-authentication-with-rsauth.md)), error handler, request id, request logger, `JsonBody` extractor |
| `packages/logger` | tracing subscriber setup |

## Non-Negotiables

- Domain logic lives in `milestones-core`; sqlx adapters in `milestones-database`. No domain logic in repositories or handlers.
- `milestones-core` must not depend on `axum`, `sqlx`, `utoipa`, contracts, database, middleware, logger, or apps (`make boundaries`).
- Services fail with `DomainError` variants carrying human-readable messages; HTTP mapping lives in `milestones-middleware` (`HttpError`). Infrastructure failures use `DomainError::internal("<dotted.key>", error)`.
- Wire services in the composition root (`ApiContext::create` / `create_app`), store them in `AppState`, and never construct repositories in handlers.
- Contracts are for the API and the web app; core does not depend on contracts. After changing a contract struct, run `make contracts` and update the Zod schema in `packages/contracts/ts/index.ts` (it must `satisfies` the generated type).
- `apps/web` only imports `@milestones/contracts` and talks to the API over HTTP.
- `apps/` holds only runnable apps, one folder per platform; shared code lives in `packages/`, and packages never depend on apps (`make boundaries`). Tauri shells keep their files at the folder root: no `src-tauri`.
- Log with `tracing` macros and dotted keys; no `println!` / `eprintln!` / `dbg!` (Clippy denies them) and no `console.*` outside `apps/web/src/logging.ts` (Biome denies it).
- TypeScript uses alias imports only (no `./` or `../`); Rust uses `crate::` paths (no `super::` outside test modules).
- Follow [DotMCP compatibility](https://github.com/atb00ker/dotmcp/blob/main/development/rules/COMPATIBILITY.md) and the [local migration rule](.claude/rules/migrations.md).
- Dev uses `apps/api/.env.local` (API port **3000**); the web dev server runs on **4000**.

## Where to Look

- Architecture and domain workflow: [docs/adr/001-domain-driven-design.md](./docs/adr/001-domain-driven-design.md)
- Rust stack decisions: [docs/adr/003-rust-backend-stack.md](./docs/adr/003-rust-backend-stack.md)
- Contracts and TypeScript bindings: [docs/adr/004-contracts-and-type-sharing.md](./docs/adr/004-contracts-and-type-sharing.md)
- Migrations and seed: [docs/adr/002-database-migrations-and-seed.md](./docs/adr/002-database-migrations-and-seed.md)
- Authentication with rsauth: [docs/adr/005-authentication-with-rsauth.md](./docs/adr/005-authentication-with-rsauth.md)
- Environment variables: [docs/env.md](./docs/env.md)
- Shared vs local conventions, moving a change upstream or to other repos: [docs/template/README.md](https://github.com/atb00ker/template-rust-init/blob/main/docs/template/README.md) (log each one in `docs/template/changes.md`)
- Dependency boundaries: [boundaries.config.mjs](./boundaries.config.mjs)

## Claude Code

| Kind | Location |
| --- | --- |
| Rules | `.claude/rules/*.md`, loaded by path |
| Skills | [Local skills](.claude/skills/) for implementation, verification and versioning |
| Hooks | `.claude/hooks/deny-migration-edits.py`: paused until `1.0.0` (not wired in `.claude/settings.json`); the `version-bump` skill turns it back on |
| Permissions | `.claude/settings.json`: checks pre-allowed; infrastructure and database commands ask first |

Use local skills when adding domains, API routes, Bruno tests or reviewing layer boundaries. Dotted keys are for logs and infrastructure errors. Client-facing `DomainError` messages stay human-readable.

Keep the [pre-push guard](.husky/pre-push) enabled. Follow [DotMCP shipping and branch cleanup](https://github.com/atb00ker/dotmcp/blob/main/development/skills/ship-change/SKILL.md).

## Project Rules

| Rule | Topic |
| --- | --- |
| `import-paths` | TypeScript alias imports; no `./` or `../` |
| `rust-imports` | `crate::` paths; no `super::` outside test modules |
| `migrations` | Edit or reset migrations until `1.0.0`, immutable after; developer applies migrations |
| `postgres-column-alignment` | Column order in `CREATE TABLE` for row alignment |
| `structured-logging` | Dotted keys for tracing logs and infrastructure errors |
| `markdown-title-case` | Title case for Markdown headings |
| `markdown-tables` | Compact Markdown tables: `\| --- \|` separators, no column padding |
| `document-titles` | `Milestones \| <Action>` via `PageTitle` |
| `shared-css-styles` | Shared Tailwind classes in `main.css`, not TS exports |
| `parallel-db-reads` | Parallel SELECTs outside transactions, bounded by the pool |
| `rsauth` | Sign-in, sessions, and roles come from rsauth; no auth code from scratch |
