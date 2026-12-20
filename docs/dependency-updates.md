# Dependency Updates

Routine upgrades wait seven full days after publication. Dependabot enforces the delay for every configured ecosystem, and pnpm applies a 10,080-minute minimum age. Stable Cargo has no equivalent, so check the publication date of every new version in both lockfiles after `cargo update`. Pin a mature version with `cargo update -p <crate> --precise <version>` when the resolver picks a newer release.

A verified Critical advisory affecting Milestones can skip the delay. Link the official advisory in the PR and update to the smallest fixed version. For a pnpm update, use a temporary `minimumReleaseAgeExclude` entry and remove it before merging. Dependabot applies security updates without the routine cooldown.

Run `make check` and `make audit` before merging a dependency change. The scheduled security audit is tracked in [#209](https://github.com/host39/milestones/issues/209). [DotMCP dependency updates skill](https://github.com/atb00ker/dotmcp/blob/main/development/skills/dependency-updates/SKILL.md)
