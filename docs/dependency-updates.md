# Dependency Updates

Routine upgrades wait seven full days after publication. Dependabot enforces the delay for every configured ecosystem, and pnpm applies a 10,080-minute minimum age. Stable Cargo has no equivalent, so check the publication date of every new version in both lockfiles after `cargo update`. Pin a mature version with `cargo update -p <crate> --precise <version>` when the resolver picks a newer release.

A verified Critical advisory affecting Milestones can skip the delay. Link the official advisory in the PR and update to the smallest fixed version. For a pnpm update, use a temporary `minimumReleaseAgeExclude` entry and remove it before merging. Dependabot applies security updates without the routine cooldown.

Run `make check` and `make audit` before merging a dependency change. The [Security workflow](../.github/workflows/security.yml) runs the same audit on every pull request and each week. An accepted advisory in [`deny.toml`](../deny.toml) needs a reason and a review date. [DotMCP dependency updates skill](https://github.com/atb00ker/dotmcp/blob/main/development/skills/dependency-updates/SKILL.md)
