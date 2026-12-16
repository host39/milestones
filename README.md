<!-- markdownlint-disable MD033 MD041 -->

<div align="center">

<img src="docs/brand/logo/svg/milestones-icon.svg" width="88" height="88" alt="" />

# Milestones

[![Status](https://img.shields.io/badge/status-planning-lightgrey)](https://github.com/host39/milestones/issues/2)
[![Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)](https://react.dev/)
[![PostgreSQL](https://img.shields.io/badge/PostgreSQL-SQLite-336791?logo=postgresql&logoColor=white)](https://www.postgresql.org/)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-lightgrey)](./LICENSE.md)

</div>

Milestones is a self-hosted tool for managing long-term projects, in the spirit of GitHub Projects. Work is organised in four levels:

- **Goals**: ongoing areas such as Health, with no dates or progress bar.
- **Projects**: live inside a goal and complete when all their tasks are done.
- **Tasks**: the work inside a project, with optional dates.
- **Subtasks**: one level under a task, with no children of their own.

Projects can be shown as a table, a Kanban board or a Gantt chart. Tasks are planned to sync both ways with [Taskies](https://github.com/host39/taskies), so day-to-day work happens there and the long-term plan lives here. A Rust API, a web app and an Android app are planned.

---

## Status

The starter apps and API are in place. Project management features are still in planning. The roadmap and order of work are in [#2](https://github.com/host39/milestones/issues/2).

To report a vulnerability privately, follow the [security policy](./SECURITY.md).

---

## Brand

Logos, icons, colours and social images are in [`docs/brand`](docs/brand/README.md).

---

## Prerequisites

- Rust stable (see `rust-toolchain.toml`; rustup installs it on first build)
- Node.js 22 (see `.nvmrc`) and pnpm 10
- Docker (for the local Postgres database)
- Make (optional, recommended)
- Optional: [`watchexec`](https://github.com/watchexec/watchexec) (`cargo install --locked watchexec-cli`) to restart the API on change

---

## Quick Start

```bash
make setup          # install, create local env files, start Postgres, migrate + seed
make dev            # Postgres, API on :3000 + web on :4000
```

Open <http://localhost:4000> to try the sample workspace. Run `make dev-web` for the web UI or `make dev-desktop` for Tauri without starting the API. The sample workspace stores edits in the current browser or app. The OpenAPI document is at <http://localhost:3000/doc> and Swagger UI at <http://localhost:3000/ui>.

For a single app:

```bash
make dev-api        # starts Postgres, API only on :3000
make dev-web        # web only on :4000
```

---

## Make Commands

| Command | Description |
| --- | --- |
| `make install` | Install pnpm and Cargo dependencies |
| `make update` | Update dependencies within semver ranges |
| `make update-latest` | Update pnpm dependencies to latest stable; bump Cargo versions in `Cargo.toml` by hand |
| `make setup` | Install, create local env files, start DB, migrate, seed |
| `make api-env` | Create the local API env file with fresh authentication secrets |
| `make dev` | Start Postgres, then run API + web in parallel |
| `make dev-api` | Start Postgres, then run the API only |
| `make dev-web` | Run the web dev server only |
| `make migrate` | Apply migrations + readonly grants |
| `make seed` | Apply local SQL seed files |
| `make migrations` | Scaffold a migration pair (`name=create_widgets`) |
| `make contracts` | Regenerate TypeScript bindings from the Rust contracts |
| `pnpm db:stop` / `pnpm db:reset` | Stop or reset the Postgres container |
| `make test` | Rust and TypeScript unit tests |
| `make test-db` | Tests that need Postgres |
| `make test-bruno` | Bruno API tests |
| `make lint` | rustfmt, Clippy, Rust import paths, Biome, markdownlint |
| `make format` | Auto-fix lint and format |
| `make type-check` | `cargo check` + TypeScript across the workspace |
| `make boundaries` | Enforce crate dependency rules |
| `make check` | format + lint + type-check + test + boundaries |
| `make ci` | Same checks without writes, plus contract drift |
| `make build` | Release binaries + production web bundle |
| `make desktop` | Linux desktop app (`.deb`, AppImage) into `packages/native/target/release/bundle/` (needs WebKitGTK) |
| `make apk` | Android debug APK (needs the Android SDK, the NDK in `NDK_HOME`, and Java 21) |
| `make native-check` | rustfmt, Clippy, and tests of the Tauri apps and `packages/native` |
| `make dev-desktop` | Web dev server (:4000) plus the desktop app around it |
| `make clean` | Wipe build output, dependencies, and the database volume |

After `make update` or `make update-latest`, run `make check` to catch breaking changes.

---

## Package Map

| Path | Package | Responsibility |
| --- | --- | --- |
| `apps/api` | `milestones-api` | axum HTTP adapter; composition root, OpenAPI routes, server and Lambda entrypoints |
| `apps/web` | `@milestones/web` | Rsbuild + React Router SPA (minimal placeholder); the UI every Tauri app loads |
| `apps/dap` | `milestones-dap` + `@milestones/dap` | Tauri 2 shell for Linux, Windows, macOS ([README](./apps/dap/README.md)) |
| `apps/apk` | `milestones-apk` + `@milestones/apk` | Tauri 2 shell for Android ([README](./apps/apk/README.md)) |
| `apps/ios` | `milestones-ios` + `@milestones/ios` | Tauri 2 shell for iOS, builds only on macOS ([README](./apps/ios/README.md)) |
| `packages/native` | `milestones-native` | Shared Rust for the Tauri shells; root of their own Cargo workspace ([README](./packages/native/README.md)) |
| `packages/core` | `milestones-core` | Domain entities, services, ports, shared errors and types |
| `packages/database` | `milestones-database` | Postgres pool, env, migrations, seed, sqlx repositories |
| `packages/middleware` | `milestones-middleware` | CORS, auth guard (real authentication: rsauth, [ADR-005](./docs/adr/005-authentication-with-rsauth.md)), error handler, request id, request logger |
| `packages/logger` | `milestones-logger` | tracing subscriber (readable locally, JSON elsewhere) |
| `packages/contracts` | `milestones-contracts` + `@milestones/contracts` | Shared DTOs: OpenAPI schemas, TypeScript bindings, Zod schemas |

---

## Environment Variables

`make setup` creates `apps/api/.env.local` with authentication secrets and copies the web sample to `apps/web/.env.local` when those files are missing. See [Environment Variables](./docs/env.md) for deployment secrets and first-administrator setup.

---

## Documentation

- [Security policy and supported versions](./SECURITY.md) and [threat model](./docs/security/threat-model.md)

- [Product idea](./docs/product/idea.md), [requirements](./docs/product/requirements.md), [coverage](./docs/product/coverage.md), and [delivery plan](./docs/delivery-plan.md)

- [Planning data model and Taskies mapping](./docs/product/data-model.md)

- [Workspace UI and design system](./docs/workspace-ui.md)

- **Architecture**: [docs/adr/001-domain-driven-design.md](./docs/adr/001-domain-driven-design.md) (layering, dependency rules, adding a domain end to end)
- **Rust backend stack**: [docs/adr/003-rust-backend-stack.md](./docs/adr/003-rust-backend-stack.md)
- **Contracts shared with the web app**: [docs/adr/004-contracts-and-type-sharing.md](./docs/adr/004-contracts-and-type-sharing.md)
- **Migrations and seed**: [docs/adr/002-database-migrations-and-seed.md](./docs/adr/002-database-migrations-and-seed.md)
- **Authentication**: [docs/adr/005-authentication-with-rsauth.md](./docs/adr/005-authentication-with-rsauth.md) (use rsauth, never hand-rolled auth)
- **Environment variables**: [docs/env.md](./docs/env.md)
- **OpenAPI / Swagger**: [docs/openapi.md](./docs/openapi.md)
- **Deployment**: [container](./docs/deployment-container.md) or [AWS Lambda](./docs/deployment-lambda.md)
- **Shared conventions** (what flows from this template to other repos, and how): [docs/template/README.md](https://github.com/host39/template-rust-init/blob/main/docs/template/README.md)
- **Claude Code**: [CLAUDE.md](./CLAUDE.md)
  - **Rules** (auto-applied by path): `.claude/rules/*.md`
  - **Skills** (on demand): `/add-domain`, `/architecture`, `/api-response-patterns`, `/bruno-tests`, `/dotted-error-messages`, `/undraw-illustrations`, `/brand-kit`, `/code-quality`, `/security-check`, `/agent-workflows`, `/feature-conductor`, `/version-bump` in `.claude/skills/`
  - **Hooks**: `.claude/hooks/`, wired in `.claude/settings.json`

---

## License

[PolyForm Noncommercial 1.0.0](./LICENSE.md). The [template license and required notice](./LICENSE) are included.
