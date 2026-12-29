---
name: homelab-deploy
description: Specify and verify the PostgreSQL and Docker deployment for a new self-hosted application.
---

# Homelab Deployment

Use this default for hosted applications. Match existing product constraints for libraries, offline clients and already deployed systems.

## Runtime Contract

- Support PostgreSQL as the server database. Ship the Rust HTTP server in Docker. Omit Lambda, SQLite server adapters, S3 requirements and extra deployment targets unless the owner adds them.
- Prefer a multi-stage build and a non-root `scratch` runtime containing one static server binary, required CA certificates and essential bundled assets. Build with the lockfile. Verify the final executable has no missing dynamic loader or libraries. Keep compilers, package managers, local configuration and secrets out of the image.
- Terminate public TLS at nginx or the operator's reverse proxy. Serve HTTP on a restricted backend network. Trust forwarded headers only from configured proxies. Use the public origin for browser security. Continue verifying outbound TLS. Keep certificate issuance and renewal at the proxy.
- Provide a simple deployment example with a persistent database volume and, where needed, a local data volume writable by the runtime UID. Keep database ports private and expose only the intended HTTP listener. Use health and readiness probes that work with a shell-free image. Handle termination signals gracefully.

## First Run and Upgrades

1. Document required variables and safe defaults in a sample. Allow the administrator to prefill a private environment file. Prefer a separate, idempotent `setup` command when secrets need generation. Create only missing values, with restrictive permissions. Keep them out of logs. Use the official first-administrator flow when accounts are enabled.
2. Embed migrations in the binary. With `AUTO_MIGRATE=true` by default, compare recorded versions and checksums, serialize competing startups, run the provider schema first and apply only pending application migrations before listening. Reject failed, divergent or newer histories. Never repair drift by dropping data.
3. With `AUTO_MIGRATE=false`, verify the schema without writes and fail with an actionable error if it is stale. Offer `server migrate` for deliberate application. Keep optional grants and seeds explicit. Permission to run disposable tests does not authorize changing an operator database.
4. Keep startup repeatable. Test a fresh install, a second start, a pending migration, disabled mode and a mismatched history. Check readiness, shutdown, volume ownership and persistence. For file-backed apps verify database and files can be backed up consistently and recovered together in an isolated instance.

Record the image or commit tested, configuration names, recovery procedure and any operator steps. A successful image build alone proves packaging. Runtime claims need an actual startup check.
