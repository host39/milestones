---
paths:
  - "packages/database/migrations/**"
  - "packages/database/src/repositories/**"
---

# Migrations

Migrations in `packages/database/migrations/` are plain SQL applied by sqlx.

## Before 1.0

Use [DotMCP compatibility](https://github.com/atb00ker/dotmcp/blob/main/development/rules/COMPATIBILITY.md) to check whether the target schema can be recreated. Keep applied migrations intact for persistent installations.

1. For disposable schemas, prefer one reversible baseline migration. Where applied migrations must be preserved, append a new SQL pair.
2. Scaffold a first migration with `make migrations name=<snake_case_name>`; keep `.down.sql` an exact revert of `.up.sql`.
3. Follow the `postgres-column-alignment` rule.
4. Implement repository changes in `packages/database/src/repositories/` and register new tables in `packages/database/src/operations/describe/mod.rs` so readonly grants stay in sync.
5. Verify the affected behavior with isolated PostgreSQL fixtures. Leave changes to configured databases to the operator.

## From 1.0

Committed migrations are immutable: sqlx checksums every applied migration, so add a new migration for every change. The hook `.claude/hooks/deny-migration-edits.py` enforces this; it is paused until the `1.0.0` release (not wired in `.claude/settings.json`), and the `version-bump` skill turns it back on with the `1.0.0` bump.

## Not Allowed

- Applying or reverting migrations: `make migrate`, `cargo run -p milestones-database --bin migrate`, `sqlx migrate run` or `revert`. Server startup can apply pending migrations when `AUTO_MIGRATE` is enabled. See [ADR-002](../../docs/adr/002-database-migrations-and-seed.md) before starting the server against a configured database.
