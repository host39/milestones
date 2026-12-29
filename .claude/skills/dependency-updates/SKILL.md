---
name: dependency-updates
description: Review dependency upgrades. No release wait before 1.0.0, a four-day wait from 1.0.0 on, and verified Critical CVE fixes first.
---

# Dependency Updates

## Before 1.0.0

New versions do not wait. Development moves fast until then, so the owner suspended the release wait. Inspect provenance, release notes, manifests and lockfiles, verify affected behavior and merge when the checks pass. Do not hold an update because of its age.

Write the missing wait down as zeros, because a tool without a setting brings its own wait. Dependabot waits three days, and pnpm 11 and later wait one.

| Tool | Before 1.0.0 | From 1.0.0 on |
| --- | --- | --- |
| `.github/dependabot.yml`, every ecosystem | `cooldown: default-days: 0` | `cooldown: default-days: 4` |
| `pnpm-workspace.yaml` | `minimumReleaseAge: 0` | `minimumReleaseAge: 5760` (minutes) |
| `.github/zizmor.yml`, rule `dependabot-cooldown` | `disable: true` | `config: days: 4` |
| Cargo | No setting | No setting, check by hand |

The change that sets a repository's version to 1.0.0 also moves it to the last column. A repository whose version follows an upstream project does so with the first release that its owner calls stable.

## From 1.0.0 On

Use the upstream publication time for the exact version or action release being added. Wait at least four full days before merging routine updates. For grouped PRs, check the newest new version, including additions that appear only in the lockfile. A PR's creation date does not establish release age.

| Triage | Action |
| --- | --- |
| Published at least four days ago | Inspect provenance, release notes, manifests and lockfiles. Verify affected behavior and merge when safe. |
| Published less than four days ago, or age is unverified | Keep the update open. Record the next eligible date when known. |
| Verified Critical CVE affecting the repository | Expedite the smallest update that fixes it. Keep unrelated bumps on the usual schedule. |

Set crates that are too new back with `cargo update -p <crate> --precise <version>`. Use narrowly scoped exceptions for verified Critical fixes when a tool needs one.

## Always

For a verified Critical CVE, link the official advisory, confirm the affected and fixed versions, and verify the affected paths.

Prefer publication metadata from the registry or the upstream release, and verify action pins against the official release tag. Treat unexpected changes, unexplained integrity differences, or failing checks as reasons to investigate before merging. For an authorized expedited merge, document any outstanding checks and respect required branch protections.

In autonomous mode, when a feature or fix branch is open anyway, run the repository's target that raises versions on it (`make help` names it, such as `make update-latest`), so the updates share its review and CI run. Keep them in a commit of their own. When a person reads each pull request, updates get their own one.
