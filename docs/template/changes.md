# Template Sync History

## 2026-12-20

| RustInit change | Milestones adoption |
| --- | --- |
| Exact CORS configuration | Only serialized origins are accepted. Invalid entries stop startup. The local development HTTP allowance and response headers for native clients are retained. |
| Minimal API information | `GET /` returns `status`. Liveness and readiness keep their existing routes. |
| Local API explorer | The `docs` Cargo feature and `ENVIRONMENT=local` control `/doc` and `/ui`. The homelab image omits the feature. |
| Transport security | API and web responses carry a one-year HSTS policy for the browser-facing HTTPS reverse proxy. The container still serves HTTP. |
| Database credentials | `Debug` redacts both the owner and read-only passwords. |
| Dependency age and audits | Dependabot and pnpm enforce the routine cooldown. Stable Cargo follows the manual rule. `make audit` checks both Cargo workspaces and production npm dependencies. The Security workflow runs the same checks and zizmor on pull requests, on `main`, and weekly. `deny.toml` accepts the same two OPAQUE advisories as RSAuth until [opaque-ke 5](https://github.com/atb00ker/rsauth/issues/134), with a review date of 2027-03-20. |
| Container and workflow inputs | Compose pins PostgreSQL. The API build uses the pinned Rust image without an extra package install. Workflows use the runner's Rustup and pinned action revisions. |
| iOS lockfile | Milestones currently has no iOS CI build. The deferred iOS release remains tracked in [#176](https://github.com/host39/milestones/issues/176). |
| Error envelopes | Client domain errors include a machine-readable code and any available structured details. Internal errors retain their generic public response. |
