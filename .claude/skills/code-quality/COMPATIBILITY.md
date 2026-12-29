# Compatibility

The version decides about code. The owner decides about data.

- Before 1.0.0 there is no backward compatibility. Treat the project as new and build the current design directly. Remove superseded paths, tests, documentation, links and environment keys in scope. Keep no legacy aliases, pointer files, fallback behavior, migration shims or speculative backfills.
- When a contract changes, update all owned producers, consumers, bindings and tests in the same change. A contract that someone else sets, such as a protocol, a supplied binary or an external service, is met as it is.
- The version never permits deleting data. An installation that runs may hold real records, so a step that would lose them needs the owner's permission.
- Edit or consolidate baseline migrations only when the project's migration policy permits it and the affected databases are disposable.
- From 1.0.0 onward, follow the project's compatibility policy and [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html). A version bump needs the owner's permission, as [shipping](../ship-change/SKILL.md#finish) lists. Raise a version with the target's own version skill when it has one.

## Migrations

- For a disposable greenfield schema, prefer one reversible baseline where the project allows it. A changed checksum can require fresh infrastructure. State that consequence and test on a disposable instance.
- Once migrations are immutable, append a new one and verify upgrade and rollback under the project's policy.
- Preserve the target's migration hooks. Never infer permission to seed, reset, deploy or overwrite from a version number.
