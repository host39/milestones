---
name: run-checks
description: Select local and CI verification from the diff, minimize repeated builds and diagnose failed checks.
---

# Run Checks

Read the actual scripts first. Compute the complete change against the intended base, including local edits, new files, both sides of renames and deleted paths. Use the union of affected checks. Include consumers of shared code. Unknown paths, an untrusted base, changed routing logic or a manual full run require broad checks.

| Changed area | Local proof before push | CI scope |
| --- | --- | --- |
| Prose and rules | Check links, examples, formatting and references | Documentation checks |
| Hooks, generators, scripts | Run in disposable repositories with positive and negative cases | Tool tests and affected generated output |
| Rust API or database | Format, strict Clippy, unit tests, boundaries, changed HTTP flows and isolated PostgreSQL tests | Rust, database and relevant API smoke |
| Web or PWA | Lint, types, unit tests, production build and affected browser and accessibility flows | Web checks, affected packaged consumers |
| Shared contract, auth boundary or schema visible to clients | Regenerate, validate drift, verify real producer and consumers together | API and all affected clients |
| Native application | Shared code tests and build the affected target | Selected platforms only |
| Container or startup | Validate Dockerfile and Compose, run fresh and repeat startup on an isolated service where permitted | Image build and smoke |
| Hot path, query, startup or bundle | The [performance checks](../code-quality/PERFORMANCE.md) that fit, and a comparison with the earlier result on the same machine | Size budgets where the project has them |
| Dependencies, toolchain or workflow | Verify lockfiles, dependency graph, job routing and affected builds | All possibly affected jobs |

## Work Locally

1. Start with a behavioral test, a real input and a clear expected result. Check a relevant invalid or denied case. Add focused regression coverage for defects. Use a local mock such as Mockoon for fast UI iteration when useful. Keep fixtures aligned to the contract and verify the actual integration once.
2. Use existing tools for deterministic fixes. Inspect the diff after generators or autofix. Use one Cargo invocation at a time per shared target, one feature set and a debug profile while iterating. Run the narrowest crate or failing test first. Preserve dependency and build caches. Avoid `cargo clean`. Save full logs locally and preserve the command exit status.
3. Before pushing, run the applicable repository gate once on the integrated candidate. For the Rust template use the target's local checks, with the [template check matrix](https://github.com/atb00ker/template-rust-init/blob/main/CLAUDE.md#local-checks) as a reference. Select only commands available in this checkout. Honor local requirements, including any full gate. Check ignored database tests actually ran. Use unique disposable databases and temporary files. Keep developer-only and configured-database operations under their existing authorization.
4. Reserve release builds for the final gate when relevant. For PWA and Android v1, exercise a representative flow and build the requested artifact. Distinguish a mock run, real service run, APK build, physical device test and GitHub release artifact. Stop when the agreed evidence exists.
5. Record commands, result counts, scope, tree, external prerequisites and unrun checks. If hooks changed files, reassess the affected checks before pushing. Never silence a lint, weaken an assertion or skip a required job to pass.

## Keep CI Lean

- Prefer a small path classifier with tested fallbacks. Exercise a docs edit, API edit, frontend edit, cross-area rename, deletion, shared input and missing base. Preserve required status names and branch protection. Use explicit conditions for expected skips. Avoid filtering away a required workflow.
- Use the smallest runner that reliably finishes with headroom. Use pinned actions, minimal permissions, lockfile caches and cancellation of superseded runs on the same branch. Never expose secrets to untrusted code. Keep privileged release work separate.
- Open a PR once related work is ready. Watch the existing run. Read the first failing step and reproduce it locally. Retry only the affected job once for a supported transient cause. Repeated timeouts require timing data and a fix. Avoid changing timeouts blindly or pushing empty commits.
- Review actual duration, repeated jobs, cache misses and flaky tests when a cycle slips. Remove duplication at the source. A long wait is a reason to work on an independent task or sleep between checks, never to spawn a polling worker.
