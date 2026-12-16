# Cleanup

A cleanup makes the repo smaller and clearer without changing what it does today. It removes; it rarely adds. Backward compatibility is covered by the `no-backward-compat` rule; this list covers the rest.

## Checklist

- **Dead code.** Unused functions, types, modules, exports, features, dependencies, env vars, scripts, Make targets, and CI steps. Let tools find them first: Clippy warnings, `cargo machete` or `cargo udeps`, `tsc --noUnusedLocals`, Biome, and a search for each export's callers.
- **Duplication.** Two copies of the same logic become one, in the layer that owns it (domain rules in the core, not in handlers or the web app).
- **Layering.** Code in the wrong layer moves to the right one; `make boundaries` stays green.
- **Comments and docs.** Delete comments that repeat the code, describe history, or are out of date. Make docs, READMEs, and `CLAUDE.md` match the code; remove docs for things that no longer exist.
- **TODOs.** Each `TODO`, `FIXME`, and `XXX` is done now, filed as an issue and removed, or deleted when no longer true.
- **Tests.** Remove tests for deleted code and tests that duplicate others. Keep coverage of behavior; never skip or delete a failing test to get green.
- **Dependencies.** Remove unused crates and packages, drop features nobody enables, keep versions in the workspace or catalog.
- **Leftovers.** Stale files, committed generated output, empty folders, old sample env keys.

## How

- Behavior stays the same. A real bug found on the way gets its own issue or its own commit with a test, never a silent fix hidden in the cleanup.
- Prefer deleting to rewriting. Add no abstractions, helpers, or options during a cleanup.
- Keep commits small and named for what they remove; leave unrelated formatting to the formatter.
