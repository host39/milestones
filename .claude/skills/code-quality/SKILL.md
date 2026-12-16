---
name: code-quality
description: Raises code quality in a repo or a change, starting with linters and formatters and going past them to naming, idiomatic code, cleanup (dead code, duplication, stale docs), performance, and removing unnecessary variables and lines. Use when asked to improve, polish, clean up, or review code quality, when finishing a feature before its PR, or when working a code quality or cleanup issue.
---

# Code Quality

The goal is a codebase a reader finds high quality: correct, idiomatic, fast enough, and with nothing in it that does not need to be there. Passing the linters is the start, not the end. The always-on `code-quality` and `no-backward-compat` rules hold the bar for every change; this skill is the full pass over a repo or an area. For security, use `/security-check`.

Files in this folder:

- [naming.md](naming.md): the full naming rules.
- [cleanup.md](cleanup.md): dead code, duplication, layering, stale docs, TODOs, tests, dependencies, leftovers.
- [examples/](examples/): good and bad pairs for Rust and TypeScript.

## 1. Tools First

Run every linter, formatter, and type checker the repo has, read the output, and fix what they report. Make sure each tool actually runs and checks the files you expect; a linter that silently skips files or a config that ignores a folder counts as broken.

| Language | Tools (use the repo's targets when they exist) |
| --- | --- |
| Rust | `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo check`, `cargo test` |
| TypeScript | `biome ci .` (or `biome check`), `tsc --noEmit`, the test runner |
| Markdown | `markdownlint` |
| Go | `gofmt -l`, `go vet`, `golangci-lint run`, `go test` |
| Dart | `dart format --set-exit-if-changed`, `flutter analyze`, the tests |
| Shell | `shellcheck` |

In repos made from the template, `make check` runs the set; `make lint` and `make type-check` run parts. Never silence a warning with an allow attribute or ignore comment to get green; fix the cause, or explain in the PR why the warning is wrong.

## 2. Names

Names carry most of the meaning. Check each name in scope against [naming.md](naming.md): correct today, short, whole words, no `From` / `Of` connectors, no type suffixes, the language's casing.

## 3. Idiomatic Code

Write each language the way its experienced users do:

- **Rust.** `?` over manual `match` on errors; iterators over index loops; `impl From` / `TryFrom` over free conversion functions; borrow instead of clone; `Option` and `Result` combinators where they read better; no `unwrap` or `expect` outside tests and proven invariants; enums over boolean flags and stringly typed values.
- **TypeScript.** Strict types, no `any`; `const` by default; narrow with type guards and discriminated unions; `async`/`await` over promise chains; small pure functions; React components that derive state instead of syncing it with effects.
- **Every language.** Early returns over deep nesting; one level of abstraction per function; no clever code where plain code works; follow the patterns the repo already uses for the same job.

See [examples/](examples/) for before and after pairs.

## 4. No Unnecessary Code

- No variable that is used once right after it is set, unless its name explains something the expression does not.
- No line, branch, parameter, or return value that changes nothing.
- No wrapper that only forwards a call, no abstraction with one implementation and no second use coming, no option nobody sets.
- No comments that repeat the code; comment only the why the code cannot say.
- Prefer the standard library and existing helpers over new code.

## 5. Cleanup

Work through [cleanup.md](cleanup.md), and remove anything the `no-backward-compat` rule forbids.

## 6. Performance

- Pick the right data structure and algorithm first; watch for nested loops over growing data and repeated lookups that a map would answer.
- No needless allocations, clones, or copies in hot paths; reuse buffers where it is simple.
- No N+1 queries; batch database work and run independent reads in parallel as the repo's `parallel-db-reads` rule says.
- No blocking work on async executors; stream large data instead of loading it all.
- On the web, avoid needless re-renders and large bundles; load heavy modules on demand.
- Measure before a complex optimization, and keep simple code where the gain would be small.

## Process

1. Pick the scope: the change, an area, or the whole repo (one PR per area).
2. Run the tools and fix their findings.
3. Read the code in scope against sections 2 to 6 and improve it. Behavior stays the same; a bug found on the way gets its own commit with a test.
4. Run the tools again.

## Done When

- Every linter, formatter, type checker, and test suite runs, checks the intended files, and passes. Name any check that could not run and why.
- The code in scope meets sections 2 to 6, and the PR description lists what changed per section.
