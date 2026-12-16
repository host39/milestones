---
name: security-check
description: Runs a security check of a repo or a change (dependencies, secrets, auth, input handling, outbound requests, data isolation, crypto, config) and files or fixes the findings. Use when asked for a security check, audit, or review, or when working a security issue.
---

# Security Check

A security check looks for ways the code can be misused, ranks what it finds, and turns every finding into a fix or an issue. It is a review, not a rewrite.

## Scope

1. Read the repo's `CLAUDE.md`, its design docs and ADRs about auth, encryption, and privacy, and the issue. Note what the app protects: accounts, sessions, user data, secrets, other users' data.
2. Pick the scope: the whole repo for a security issue, otherwise the change or area named. For a whole repo, go area by area (API routes, middleware, core services, database, web app, native shells, CI) and keep notes per area.
3. Use the strongest model tier the `/agent-workflows` skill allows for security review. Never hand a security review to a smaller model than the code's author.

## Automated Checks

Run what the environment allows and record what could not run:

- Rust dependencies: `cargo audit` (install with `cargo install cargo-audit --locked`) or `cargo deny check advisories`.
- npm dependencies: `pnpm audit --prod`.
- Both ecosystems at once: `osv-scanner` on the lockfiles when available.
- Static patterns: `semgrep --config auto` when available.
- Secrets: search the tree and git history for keys, tokens, passwords, private keys, and `.env` files that were committed.
- The repo's own checks: `make check`, and `make test-db` when Postgres is available.

## Manual Review

Work through each area and note file and line for anything found:

- **Authentication and sessions.** Every route that needs a user goes through the guard; tokens are random, hashed at rest, expire, and are revoked on sign-out; no auth code written from scratch where the repo uses rsauth.
- **Authorization and data isolation.** Every query that reads or writes user data is scoped to the signed-in user or tenant; IDs from the client are never trusted alone; admin routes check the role.
- **Input handling.** Requests are validated at the edge (Zod on the web, typed extractors and contracts on the API); SQL is parameterized (sqlx macros or binds, never string formatting); file paths, sizes, and counts are bounded.
- **Outbound requests.** Any URL a user can influence is checked against SSRF (no loopback, link-local, or private ranges unless the operator allows them); timeouts and size limits are set; TLS is verified.
- **Secrets and config.** Secrets come from env, never from code or logs; sample env files hold placeholders only; errors and logs never include passwords, tokens, hashes, or personal data.
- **Crypto.** Audited libraries only, no home-made primitives; random values from a CSPRNG; keys sized and rotated as the repo's ADRs say; constant-time comparison for secrets.
- **Web app.** No `dangerouslySetInnerHTML` with user data; cookies are `HttpOnly`, `Secure`, and `SameSite`; CORS allows only configured origins; no third-party requests (fonts, CDNs, analytics).
- **Native shells.** Tauri capabilities grant only what the app uses; no remote content in the web view; IPC commands validate their input.
- **Errors.** Client-facing errors are human-readable and leak no internals; infrastructure errors stay in logs.
- **CI and supply chain.** Workflow permissions are minimal; third-party actions are pinned to a commit; no secrets exposed to pull requests from forks.
- **Denial of service.** Rate limits on sign-in and other costly routes; request body limits; pagination or limits on anything unbounded.

## Findings

Rank each finding:

| Severity | Meaning |
| --- | --- |
| Critical | Exploitable now: account takeover, data of one user readable by another, secret exposed |
| High | Exploitable with some effort or a likely misconfiguration |
| Medium | Weakens a defense or needs another bug to matter |
| Low | Hardening, hygiene, defense in depth |

- Critical and High: fix in this work, each with a test that fails before the fix.
- Medium and Low: fix when small; otherwise file an issue per finding with the file, the risk, and a suggested fix.
- Fixes follow the always-on `no-backward-compat` and `code-quality` rules: no compatibility paths kept for the vulnerable behavior.
- Do not publish exploit details for an unfixed Critical or High finding in a public issue. Tell the owner and fix it first.

## Done When

- Every automated check ran or is named as not run, with the reason.
- Every manual area was reviewed for the scope, and the PR or report lists findings by severity (or "nothing found" per area).
- Fixes pass `make check` (or the repo's full check).
