# Dependency Updates

Until `1.0.0`, dependency updates do not wait: merge one when its checks pass. Development moves fast until then. From `1.0.0` on, every new version waits four full days after its upstream release, so a compromised or broken release is likely pulled before it reaches a lock file. The shared procedure is the [DotMCP dependency updates skill](https://github.com/atb00ker/dotmcp/blob/main/development/skills/dependency-updates/SKILL.md).

## Where the Wait Is Set

| Tool | Until `1.0.0` | From `1.0.0` | Covers |
| --- | --- | --- | --- |
| Dependabot | `default-days: 0` on every ecosystem in [`.github/dependabot.yml`](../.github/dependabot.yml) | `default-days: 4` | npm, both Cargo workspaces, GitHub Actions, the API image and the Compose image |
| pnpm | `minimumReleaseAge: 0` in [`pnpm-workspace.yaml`](../pnpm-workspace.yaml) | `minimumReleaseAge: 5760` (minutes) | `pnpm install`, `pnpm update`, `make update` and `make update-latest` |
| zizmor | `disable: true` for `dependabot-cooldown` in [`.github/zizmor.yml`](../.github/zizmor.yml) | `config: days: 4` in place of `disable` | The workflow audit, which otherwise asks for seven days |
| Cargo | No setting on stable Cargo | Checked by hand | `cargo update` in `make update` and `make update-latest` resolves the newest release |

Keep the zeros. Without a setting, Dependabot waits three days, and pnpm 11 and later wait one.

## Merging an Update

Read the release notes and the manifest and lock file diff. Run `make check` and, for any Rust or npm change, `make audit`. Investigate unexpected new packages, integrity changes and failing checks before merging.

The weekly Security workflow (`cargo deny`, `pnpm audit --prod`) reports advisories that land after a merge.

## Turning the Wait Back On

The change that sets the version to `1.0.0` also sets every value in the third column and removes the comments about `1.0.0` beside them. From then on:

1. Find the upstream publication time of each new version, including versions that appear only in a lock file. For a grouped PR, the newest version sets the date. The PR's creation date does not count.
2. Keep the PR open until that version is four full days old. Note the next eligible date on the PR when it is known.
3. After a local `make update`, look up the publication time of every crate version that changed in `Cargo.lock` (crates.io lists it on each version page). Revert any crate younger than four days with `cargo update -p <crate> --precise <older version>`.

A fix skips the wait only when the advisory is rated Critical and the repository uses an affected version. Link the official advisory in the PR. Record the affected range, the fixed version and how the vulnerable path was checked. Update only the affected package to the smallest fixed version. Dependabot security updates ignore the wait. For a local pnpm update, add the package to `minimumReleaseAgeExclude` in `pnpm-workspace.yaml` and remove the entry in the same PR.
