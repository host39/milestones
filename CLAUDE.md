# Milestones Development

Milestones is a self-hosted tool for long-term planning (goals, projects, tasks and subtasks): an axum API and one Rsbuild/React workspace for the browser and the Tauri 2 desktop and Android shells.

Before starting a substantial task, check the current [DotMCP development working agreement](https://github.com/atb00ker/dotmcp/blob/main/development/CLAUDE.md) and its linked rules and skills on the default branch. Follow the guidance relevant to the task alongside the user’s latest instructions and this repository’s instructions. If DotMCP is unavailable, use the owner’s reviewed brief and local guidance, and report the access limitation.

Start with the [DotMCP development working agreement](https://github.com/atb00ker/dotmcp/blob/main/development/CLAUDE.md). Follow its links for the current task, including planning, review and shipping. This file maps those steps to the workspace. When private DotMCP access is unavailable, use the owner's reviewed brief and the repository's own instructions.

## Workspace

| Area | Local guidance |
| --- | --- |
| Layers and dependencies | [Architecture](.claude/skills/architecture/SKILL.md), [ADR-001](docs/adr/001-domain-driven-design.md) and [boundary checks](boundaries.config.mjs) |
| Domain features | [Add a domain](.claude/skills/add-domain/SKILL.md) in `packages/core`, implement ports in `packages/database` and, for encrypted accounts, `packages/device`, add routes in `packages/planning` and wire services in `apps/api` |
| Encrypted accounts | [Guide](docs/encryption.md), [ADR-006](docs/adr/006-end-to-end-encryption.md), `packages/client`, `packages/device`, `packages/wasm` and `apps/web/src/encryption`. RSAuth has all the cryptography |
| Tauri apps and MCP tools | [Native workspace](packages/native/README.md), [MCP](docs/mcp.md) and `packages/tools` |
| HTTP and shared types | [API response patterns](.claude/skills/api-response-patterns/SKILL.md), [contract generation](docs/adr/004-contracts-and-type-sharing.md) and [Bruno tests](.claude/skills/bruno-tests/SKILL.md) |
| Authentication | [RSAuth integration](.claude/rules/rsauth.md) in `packages/middleware` and [ADR-005](docs/adr/005-authentication-with-rsauth.md) |
| Database and runtime | [SQLx migrations](.claude/rules/migrations.md), [container deployment](docs/deployment-container.md) and [environment variables](docs/env.md) |
| Logs and errors | [Structured logging](.claude/rules/structured-logging.md) and [error messages](.claude/skills/dotted-error-messages/SKILL.md) |
| Web and assets | [Page titles](.claude/rules/document-titles.md), [shared styles](.claude/rules/shared-css-styles.md), [illustrations](.claude/skills/undraw-illustrations/SKILL.md) and [brand assets](.claude/skills/brand-kit/SKILL.md) |
| Access and data review | [Milestones security review](.claude/skills/milestones-security-review/SKILL.md) for authorization, sharing, encrypted records, backups, deployment and MCP |
| Maintenance | [Version files and migration hook](.claude/skills/version-bump/SKILL.md), [dependency updates](docs/dependency-updates.md) and [security threat model](docs/security/threat-model.md) |

The [package map](README.md#package-map) describes the checkout. Read applicable [path rules](.claude/rules/) for the files you touch. The API uses port 3000 and the web dev server uses 4000 by default.

## Local Checks

Select checks using [DotMCP's verification guidance](https://github.com/atb00ker/dotmcp/blob/main/development/skills/run-checks/SKILL.md) and the repository's [CI path selection](scripts/ci-scope.sh). Run commands from the workspace root. `make tools` installs what `make wasm` needs once.

| Change | Commands |
| --- | --- |
| Markdown, rules or skills | `pnpm check:markdown` and `pnpm exec markdownlint ".claude/**/*.md"` for hidden instructions. Verify changed links and examples. |
| Rust | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `bash scripts/lint-rust-imports.sh`, `cargo test --workspace`, `pnpm boundaries`, `pnpm check:egress` |
| Web | `make wasm`, `pnpm check:all`, `pnpm type-check`, `pnpm test`, `pnpm --filter @milestones/web build`, `pnpm --filter @milestones/web exec playwright test`, `pnpm check:egress` |
| Contracts | `make contracts` regenerates `packages/contracts/ts/generated/`. Review new files, update the Zod validators and check API and web consumers. |
| Database or API behavior | `bash scripts/with-env.sh apps/api/.env.local cargo test --workspace -- --ignored` runs PostgreSQL tests. `bash scripts/with-env.sh apps/api/.env.local bash scripts/test-device.sh` runs the planning tests with encrypted accounts (`packages/client` and `packages/device`). `bash scripts/test-bruno.sh` runs API tests and can start the server. Verify that both use isolated fixtures first. |
| Tauri apps | `make native-check` (needs WebKitGTK); `make desktop`, `make dmg`, `make exe` and `make apk` build the packages |
| Integrated workspace or dependency changes | `make check` formats files, runs lint, type checks, tests and boundaries. CI regenerates TypeScript bindings to check for drift. After a dependency change, `make audit` checks advisories, licenses and sources against [`deny.toml`](deny.toml); the Security workflow runs it too. |

Use `make help` to discover optional targets in this checkout. The Tauri shells use a separate Cargo workspace with platform-specific prerequisites. Consult [platform scope](https://github.com/atb00ker/dotmcp/blob/main/development/rules/PLATFORMS.md) before starting platform work.

After a Biome upgrade, run `pnpm biome migrate --write` if fields are deprecated. Keep the local schema path in `biome.json`.

## Local Safeguards

- [Claude permissions](.claude/settings.json) govern local commands. `make setup`, `make dev` and `make dev-api` start infrastructure. Setup also migrates and seeds. Starting the server can apply migrations. Keep configured database changes and resets under developer control. `make clean` deletes the database volume.
- Husky runs [staged checks](.husky/pre-commit) and the [push guard](.husky/pre-push). Refresh the cached default after a branch change with `git remote set-head origin --auto`. The [local deletion helper](scripts/delete-merged-branch) requires verified ancestry. Follow [DotMCP shipping](https://github.com/atb00ker/dotmcp/blob/main/development/skills/ship-change/SKILL.md) for rebased changes.

## Project Rules

- Domain logic lives in `milestones-core`; sqlx adapters in `milestones-database`. No domain logic in repositories or handlers.
- `milestones-core` must not depend on `axum`, `sqlx`, `utoipa`, contracts, database, middleware, logger, or apps (`pnpm boundaries`).
- Services fail with `DomainError` variants carrying human-readable messages; HTTP mapping lives in `milestones-middleware` (`HttpError`). Infrastructure failures use `DomainError::internal("<dotted.key>", error)`.
- Wire services in the composition root (`ApiContext::create` / `create_app`), store them in `AppState`, and never construct repositories in handlers.
- Contracts are for the API and the web app; core does not depend on contracts. After changing a contract struct, run `make contracts` and update the Zod schema in `packages/contracts/ts/index.ts` (it must `satisfies` the generated type).
- `apps/web` only imports `@milestones/contracts` and `@milestones/wasm`, and talks to the API over HTTP. Every planning request goes through `apps/web/src/api/browser.ts`, which answers from the device for an encrypted account.
- `apps/` holds only runnable apps, one folder per platform; shared code lives in `packages/`, and packages never depend on apps (`pnpm boundaries`). Tauri shells keep their files at the folder root: no `src-tauri`.
- Log with `tracing` macros and dotted keys; no `println!` / `eprintln!` / `dbg!` (Clippy denies them) and no `console.*` outside `apps/web/src/logging.ts` (Biome denies it).
- TypeScript uses alias imports only (no `./` or `../`); Rust uses `crate::` paths (no `super::` outside test modules).
- Follow [DotMCP compatibility](https://github.com/atb00ker/dotmcp/blob/main/development/rules/COMPATIBILITY.md) and the [local migration rule](.claude/rules/migrations.md).
- Dev uses `apps/api/.env.local` (API port **3000**); the web dev server runs on **4000**.
