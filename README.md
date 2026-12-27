<!-- markdownlint-disable MD033 MD041 -->

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/logo/svg/milestones-icon-on-dark.svg" />
  <img src="docs/brand/logo/svg/milestones-icon.svg" width="88" height="88" alt="" />
</picture>

# Milestones

[![CI](https://github.com/host39/milestones/actions/workflows/code-quality.yml/badge.svg?branch=main)](https://github.com/host39/milestones/actions/workflows/code-quality.yml)
[![Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)](https://react.dev/)
[![PostgreSQL](https://img.shields.io/badge/database-PostgreSQL-336791?logo=postgresql&logoColor=white)](https://www.postgresql.org/)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-lightgrey)](./LICENSE)

</div>

Milestones is a self-hosted tool for managing long-term projects, in the spirit of GitHub Projects. Work is organised in four levels:

- **Goals**: ongoing areas such as Health, with no dates or progress bar.
- **Projects**: live inside a goal and complete when all their tasks are done.
- **Tasks**: the work inside a project, with optional dates.
- **Subtasks**: one level under a task, with no children of their own.

The web workspace includes Table, Board, and Roadmap views. Two-way task sync is planned so day-to-day work in Taskies can stay linked to the long-term plan in Milestones. [Taskies](https://github.com/host39/taskies)

---

## Status

The browser workspace uses RSAuth and PostgreSQL to sign in and create goals, projects and tasks. The repository also includes Tauri 2 shells for desktop and Android. [Roadmap #2](https://github.com/host39/milestones/issues/2)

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
- The `wasm32-unknown-unknown` target and the `wasm-bindgen` CLI (`make tools` installs both once)
- OpenSSL (for the local HTTPS web server)
- Optional: [`watchexec`](https://github.com/watchexec/watchexec) (`cargo install --locked watchexec-cli`) to restart the API on change

---

## Quick Start

```bash
make tools          # once: the Rust target and CLI for WebAssembly
make setup          # install, create local env files, start Postgres, migrate + seed
make dev            # Postgres, API on :3000 + web at https://localhost:4000
```

Open <https://localhost:4000> to sign in. `make dev` generates a localhost HTTPS certificate that your browser may ask you to approve. Use `AUTH_SETUP_TOKEN` from `apps/api/.env.local` when creating the first administrator. Run `make dev-desktop` to try the local Tauri sample. The OpenAPI document is at <http://localhost:3000/doc> and Swagger UI at <http://localhost:3000/ui>.

Create a goal, open it, create a project inside it, and add a task to the project. Reload the page and open the same project to verify that the task was saved.

For a single app:

```bash
make dev-api        # starts Postgres, API only on :3000
make dev-web-https  # HTTPS web only, using an API already running on :3000
```

For Android, follow the [debug APK and device setup](./apps/apk/README.md) to run the same planning flow on a phone or emulator.

---

## Make Commands

| Command | Description |
| --- | --- |
| `make install` | Install pnpm and Cargo dependencies |
| `make update` | Update dependencies within semver ranges |
| `make update-latest` | Update pnpm dependencies to latest stable; bump Cargo versions in `Cargo.toml` by hand |
| `make tools` | Install the Rust target and the CLI that build the web app’s WebAssembly |
| `make wasm` | Build the engine of encrypted accounts for the web app, after a change to the Rust code it uses |
| `make setup` | Install, create local env files, start DB, migrate, seed |
| `make api-env` | Create the local API env file with fresh authentication secrets |
| `make dev` | Start Postgres, then run API + web in parallel |
| `make dev-api` | Start Postgres, then run the API only |
| `make dev-web-https` | Run the HTTPS web dev server with the loopback API proxy |
| `make dev-web` | Run the HTTP web dev server for Tauri |
| `make migrate` | Apply migrations + readonly grants |
| `make seed` | Apply local SQL seed files |
| `make migrations` | Scaffold a migration pair (`name=create_widgets`) |
| `make contracts` | Regenerate TypeScript bindings from the Rust contracts |
| `pnpm db:stop` / `pnpm db:reset` | Stop or reset the Postgres container |
| `make test` | Rust and TypeScript unit tests |
| `make audit` | Dependency advisories, licenses, and sources (needs `cargo-deny` and the network) |
| `make check` | Format, lint, type-check, test, and check dependency boundaries |
| `make build` | Release binaries + production web bundle |
| `make mcp` | Package of the [local AI connector](./docs/mcp.md#ai-clients-on-your-computer) for Linux into `target/mcp/` (needs `musl-tools`) |
| `make desktop` | Linux desktop app (`.deb`, AppImage) into `packages/native/target/release/bundle/` (needs WebKitGTK) |
| `make apk` | Android debug APK (needs the Android SDK, the NDK in `NDK_HOME`, and Java 21) |
| `make native-check` | rustfmt, Clippy, and tests of the Tauri apps and `packages/native` |
| `make dmg`, `make exe` | macOS disk image (on a Mac) and Windows installer (on Windows), [not signed](./apps/dca/README.md) |
| `make dev-desktop` | Web dev server (:4000) plus the desktop app around it |
| `make clean` | Wipe build output, dependencies, and the database volume |

After `make update` or `make update-latest`, run `make check` to catch breaking changes.

---

## Package Map

| Path | Package | Responsibility |
| --- | --- | --- |
| `apps/api` | `milestones-api` | axum HTTP adapter; composition root, OpenAPI routes, HTTP server and environment generator |
| `apps/web` | `@milestones/web` | Rsbuild and React Router UI shared by the browser and Tauri shells |
| `apps/dca` | `milestones-dca` + `@milestones/dca` | Tauri 2 shell for Linux, Windows, macOS ([README](./apps/dca/README.md)) |
| `apps/dmg`, `apps/exe` | none | Package settings of the macOS disk image and the Windows installer |
| `apps/apk` | `milestones-apk` + `@milestones/apk` | Tauri 2 shell for Android ([README](./apps/apk/README.md)) |
| `apps/mcp` | `milestones-mcp` | MCP server over stdio for AI clients on a person's computer, also for encrypted accounts ([ADR-007](./docs/adr/007-ai-apps-and-taskies-for-encrypted-accounts.md)) |
| `packages/native` | `milestones-native` | Shared Rust for the Tauri shells; root of their own Cargo workspace ([README](./packages/native/README.md)) |
| `packages/core` | `milestones-core` | Domain entities, services, ports, shared errors and types |
| `packages/database` | `milestones-database` | Postgres pool, env, migrations, seed, sqlx repositories |
| `packages/middleware` | `milestones-middleware` | CORS, auth guard (real authentication: rsauth, [ADR-005](./docs/adr/005-authentication-with-rsauth.md)), error handler, request id, request logger |
| `packages/logger` | `milestones-logger` | tracing subscriber (readable locally, JSON elsewhere) |
| `packages/backup` | `milestones-backup` | The backup archive: writing, checking and reading it, on the server and on a device |
| `packages/planning` | `milestones-planning` | Planning routes over the core services, for the server and for a device with an encrypted account ([ADR-006](./docs/adr/006-end-to-end-encryption.md)) |
| `packages/client` | `milestones-client` | An unlocked encrypted account: keys, synchronization, sharing, files, and turning encryption on and off ([ADR-006](./docs/adr/006-end-to-end-encryption.md)) |
| `packages/device` | `milestones-device` | The records of an unlocked encrypted account in memory, behind the same ports as the database ([ADR-006](./docs/adr/006-end-to-end-encryption.md)) |
| `packages/wasm` | `milestones-wasm` + `@milestones/wasm` | `packages/client` as WebAssembly, for the web app. `make wasm` builds it |
| `packages/tools` | `milestones-tools` | MCP protocol, tools, resources and prompts on core services |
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
- **End-to-end encryption**: [docs/encryption.md](./docs/encryption.md)
- **Data on the server**: [docs/server-data.md](./docs/server-data.md) (every stored field, and what encryption covers)
- **OpenAPI / Swagger**: [docs/openapi.md](./docs/openapi.md)
- **Deployment**: [homelab Docker Compose with PostgreSQL](./docs/deployment-container.md)
- **Claude Code**: [CLAUDE.md](./CLAUDE.md)
  - **Rules** (auto-applied by path): `.claude/rules/*.md`
  - **Skills**: [Project skills](.claude/skills/) and the [shared development guide](https://github.com/atb00ker/dotmcp/blob/main/development/CLAUDE.md)
  - **Hooks**: `.claude/hooks/`, wired in `.claude/settings.json`

---

## License

[PolyForm Noncommercial 1.0.0 and the RustInit required notice](./LICENSE).

See [BRANDING.md](BRANDING.md) for logo and icon reuse, including in forks.
