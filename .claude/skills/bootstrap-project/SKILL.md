---
name: bootstrap-project
description: Start a repository, integrate with an existing system or handle a transfer without losing work.
---

# Bootstrap a Project

Confirm the target URL, repository ID, owner, default branch, visibility, permissions, branch rules and current checkout. Resolve redirects. Read matching project notes, local instructions, active PRs and issues. Identify the requested scope and make the plan before writing code. A new product starts with [its idea](../shape-idea/SKILL.md), which writes the three documents that scope comes from.

## Choose the Starting Point

| Repository state | Action |
| --- | --- |
| No commits | Confirm scope from the issues. If an authorized project needs a base for PRs, initialize its intended default branch with a minimal first commit. |
| README, license or other metadata only | Preserve those files and the history. Scaffold only the requested product. |
| Starter or partial implementation | Identify missing behavior and adapt the existing structure. Review each proposed addition against existing work. |
| Working system, external binary or active development | Follow the adoption steps below and identify the boundaries the task owns. |

## Adopt an Existing System

- Inspect binaries, entry points, public contracts, tests, data, configuration, deployment and outstanding changes. Distinguish delivered behavior from work in progress. Preserve existing instructions, hooks, uncommitted changes, credentials and operator data.
- Integrate through the existing interfaces. Keep supplied components and their configuration intact. Scope template imports to missing pieces. Review every overwrite or deletion against the task. Compatibility preferences apply within the change's ownership boundaries.
- If a dependency is missing or incompatible, verify the contract, record the blocker and continue independent work. Use a mock against a known contract where helpful. Verify real integration and a representative existing behavior before marking it complete.

## Scaffold an Application

The layout, the layers and the commands for each language are in [code quality](../code-quality/SKILL.md). Another stack than Rust keeps the same folders and layers.

Use the [Rust template starter and generator instructions](https://github.com/atb00ker/template-rust-init/blob/main/README.md#bootstrapping-a-new-project) for a new Rust application. Inspect the current generator and its exclusions. Generate in a fresh sibling directory, using the options that match the approved scope and existing Git setup.

Review the diff and import only in-scope files. Apply [platform scope](../ship-change/PLATFORMS.md) before adding native shells. Keep Git internals, real environment files, credentials, build caches and temporary design files out of the import. Preserve the target's license and history.

Confirm names, IDs, paths, imports, ports, database names, lockfiles and generated bindings. Update relevant compatible dependencies together. For a hosted service use [homelab deployment](../homelab-deploy/SKILL.md). For accounts pin the verified [RSAuth](https://github.com/atb00ker/rsauth) facade and matching web contracts. Review new scripts before execution. Check the existing hook chain before adding a guard. Add a [project pointer](PROJECT.md) where authorized. Verify the smallest working flow in a clean checkout.

## Transfers and Shared Changes

Verify a transfer against the repository ID, expected history, live default branch and current access. Update active URLs, dependency sources and lockfiles as needed. Preserve release pins and private Git identity settings.

Keep reusable tooling in the Rust template and operating preferences in the shared development guidance. For authorized upstream work, record scope, origin and applicability in `docs/template/changes.md`. Apply reviewed changes individually to authorized consumers and verify each project's checks.
