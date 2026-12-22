---
paths:
  - "packages/middleware/src/auth.rs"
  - "packages/core/src/ports/token_verifier.rs"
  - "packages/core/src/adapters/*token_verifier.rs"
  - "**/*auth*"
  - "**/*session*"
  - "**/*password*"
---

# RSAuth Integration

For account features, follow [DotMCP security](https://github.com/atb00ker/dotmcp/blob/main/development/rules/SECURITY.md) and the [RSAuth integration guide](https://github.com/atb00ker/rsauth/blob/main/docs/integration.md).

[ADR-005](../../docs/adr/005-authentication-with-rsauth.md) describes the integration boundary: RSAuth's guard and `Actor`, with the `Caller` adapter in `packages/middleware/src/auth.rs`. Mount the provider router and guard in the API. Keep provider types behind the adapter in `packages/middleware`, outside `packages/core`. Reference `auth.users (id)` for account relationships.
