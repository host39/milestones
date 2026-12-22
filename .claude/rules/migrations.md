---
paths:
  - "packages/database/migrations/**"
  - "packages/database/src/repositories/**"
  - "packages/database/src/operations/**"
---

# SQLx Migrations

Use [DotMCP compatibility](https://github.com/atb00ker/dotmcp/blob/main/development/rules/COMPATIBILITY.md) to determine whether a baseline may change. Check the actual deployment state. For a disposable pre-1.0 schema, keep the reversible baseline consistent. For a persistent installation or a released 1.0+ schema, preserve applied checksums and append a migration.

1. Scaffold a new SQL pair with `make migrations name=<snake_case_name>` when needed. Review both the forward change and its exact rollback. Follow [column alignment](postgres-column-alignment.md).
2. Implement queries in `packages/database/src/repositories/`. Update `SCHEMA_TABLES` and sensitive column exclusions in `packages/database/src/operations/describe/mod.rs`.
3. Verify the affected path on an isolated PostgreSQL instance. A changed baseline checksum requires recreating a disposable fixture. Leave any configured database reset to the developer.
4. Check [ADR-002](../../docs/adr/002-database-migrations-and-seed.md) for startup, manual migrations, grants and seeds. Server startup can change the configured database. Use an isolated environment for integration checks.

The [migration edit hook](../hooks/deny-migration-edits.py) is dormant until then. The [version workflow](../skills/version-bump/SKILL.md) enables it at 1.0.0.
