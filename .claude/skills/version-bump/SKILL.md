---
name: version-bump
description: Changes the version of this project (the Rust workspace, the npm packages, the changelog). Use ONLY when the owner explicitly asks for a new version, for example "bump to 0.2.0" or "release 0.1.1". Never on your own initiative, never because a change looks breaking, and never as part of other work.
---

# Version Bump

The owner decides every version. Until `1.0.0`, the version changes **only when the owner says so**, to the number the owner names; a breaking change does not bump it by itself, and agents never propose a bump as part of other work. From `1.0.0` on, versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html) (breaking changes bump the major, additions the minor, fixes the patch), and the owner still says when a release happens.

Until the owner asks, every change goes under `## [Unreleased]` in `CHANGELOG.md` (once the project keeps one) and the version stays as it is.

## Where the Version Lives

One version covers the whole repository. Change all of these together, in one commit:

| File | What to change |
| --- | --- |
| `Cargo.toml` | `[workspace.package] version` (every workspace crate inherits it) |
| `Cargo.lock` | Refreshed by `cargo check --workspace` after the change above; commit it |
| `package.json` | `"version"` of the root workspace package |
| `packages/contracts/package.json`, `apps/web/package.json` | `"version"`, only for packages the project publishes or ships; private workspace packages may stay at `0.0.0` |
| `CHANGELOG.md` | Rename `## [Unreleased]` to `## [X.Y.Z] - YYYY-MM-DD` and add a fresh empty `## [Unreleased]` above it; update the compare links at the bottom if the file has them |
| `README.md`, `docs/`, `deploy/` | Any place that names the current version, such as an example image tag |

Projects created from this template add their own rows (desktop or mobile app manifests, crates outside the workspace, release scripts) when they add those files. Do not change versions inside released changelog entries, migrations, or examples that only illustrate a procedure.

When the target is `1.0.0`, turn the migration hook back on in the same commit: add a `PreToolUse` entry for `.claude/hooks/deny-migration-edits.py` to `.claude/settings.json` (matcher `Write|Edit|MultiEdit|NotebookEdit|Bash`, command `python3 "$CLAUDE_PROJECT_DIR"/.claude/hooks/deny-migration-edits.py`), drop the "Before 1.0" section of the `migrations` rule, and delete the `no-backward-compat` rule with its rows in `CLAUDE.md`. From then on committed migrations are immutable.

## Steps

1. Confirm the target version is the one the owner named, and that the repository is on the branch the owner wants released.
2. Edit the files in the table. Make sure the release's upgrade notes say what an operator or user must do (migrations, new or changed environment variables, changed defaults, whether it may be skipped).
3. Run `cargo check --workspace` (refreshes `Cargo.lock`), then `make check`.
4. Commit as `chore(release): vX.Y.Z` and push.
5. Tag `vX.Y.Z` on that commit locally (`git tag vX.Y.Z`). Cloud sessions usually cannot push tags: try `git push origin vX.Y.Z`, and if it is refused, ask the owner to push the tag.
