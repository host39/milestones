# ADR-002: Database Migrations and Local Seed

## Status

Accepted

## Context

Schema changes must be versioned and applied the same way locally, in CI, and on every release. The API must not own migrate or seed logic. Local development needs repeatable fixtures, and a read-only database role should exist for reporting or assistant tooling without access to secrets.

With sqlx there is no schema DSL to generate migrations from: the migration SQL is the schema change.

## Decision

### Migrations

- Migrations are reversible SQL pairs (`<timestamp>_<name>.up.sql` / `.down.sql`) in the database package, scaffolded with `make migrations name=<name>` and embedded in both `server` and `migrate` at compile time.
- SQLx verifies applied migration versions and checksums. Follow the [migration rules](../../.claude/rules/migrations.md) for the current release phase.
- `make migrate` (the `migrate` binary) applies migrations, then creates or updates the `readonly` role: it may connect, has `default_transaction_read_only` and a statement timeout, and gets `SELECT` only on tables registered in the schema registry (optionally excluding sensitive columns).
- The server checks and applies pending RSAuth and application migrations before listening. SQLx serializes migrations with PostgreSQL advisory locks. Set `AUTO_MIGRATE=false` to check only and use `server migrate` explicitly.

### Local Seed (SQL)

- Seed data lives in the database package under `seed/<folder>/` (`local/` for `make seed`, `dev/` for a shared development database), applied in byte-wise filename order.
- The `seed` binary refuses to run when `ENVIRONMENT=production`. Optional skip: `SEED_SKIP_IF_POPULATED=1` plus `SEED_SKIP_QUERY`.
- `make setup` runs migrate, then seed. Seed files are idempotent.

### Code Boundaries

| Concern | Consumed by |
| --- | --- |
| Migrations | Server startup, `server migrate` and standalone `migrate` |
| Readonly grants and schema registry | Explicit migration commands only |
| Seed SQL | `seed` binary (`make seed`) |
| API runtime | Reads and writes through repositories only |

## Consequences

### Positive

- Clear split between schema (migrations), fixtures (seed), and runtime (repositories).
- A fresh homelab deployment needs no separate migration service.
- No `psql` or sqlx CLI needed on developer machines; the binaries share the API's `DB_*` variables.

### Negative

- Migration SQL is written by hand, so column order and reversibility depend on review (see the `postgres-column-alignment` rule).
- Deploys depend on running `migrate` before the new API version.

### Neutral

- Tests that need Postgres are marked `#[ignore]` and run with `bash scripts/with-env.sh apps/api/.env.local cargo test --workspace -- --ignored`.

## Alternatives Considered

| Alternative | Why rejected |
| --- | --- |
| Diesel with schema-diff generation | Closest to a generated workflow, but sync-first, heavier compile times, and the CLI needs `libpq` |
| SeaORM migrations in Rust code | Migrations as code are still hand-written and add an ORM layer the template does not need |
| Require a separate migration service | Unnecessary for a single homelab server. Operators can opt into manual migrations. |

## References

- [env.md](../env.md)
- [ADR-001: Domain-Driven Design](./001-domain-driven-design.md)
- [sqlx migrations](https://docs.rs/sqlx/latest/sqlx/macro.migrate.html)
