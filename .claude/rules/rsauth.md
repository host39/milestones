---
paths:
  - "packages/middleware/src/auth.rs"
  - "packages/core/src/ports/token_verifier.rs"
  - "packages/core/src/adapters/*token_verifier.rs"
  - "**/*auth*"
  - "**/*session*"
  - "**/*password*"
---

# Authentication Comes From rsauth

When a project needs sign-in, sessions, roles, or account administration, use [rsauth](https://github.com/atb00ker/rsauth) as [ADR-005](../../docs/adr/005-authentication-with-rsauth.md) says, following rsauth's [integration guide](https://github.com/atb00ker/rsauth/blob/main/docs/integration.md).

- Do not write password hashing, session tokens, sign-in providers, lockout, or role checks from scratch.
- Mount rsauth's router and guard; keep every other use of rsauth in one adapter module in `packages/middleware`, and keep it out of core.
- Reference `auth.users (id)` instead of adding a user table.
- A method rsauth lacks belongs in rsauth, not in the project.
