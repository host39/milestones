# Container Deployment

[`apps/api/Dockerfile`](../apps/api/Dockerfile) builds a non-root Debian image with the `server` and `migrate` binaries and the compiled web app. The server serves the web app and the PostgreSQL-backed API on the same port.

## Build

From the repository root:

```bash
docker build -f apps/api/Dockerfile -t milestones-api .
```

## Run

Run the migrate binary as a one-off task before starting the API. It applies the RSAuth schema before the Milestones migrations. The API must connect to PostgreSQL and verify the RSAuth schema before it can listen for requests.

```bash
docker run --rm --env-file api.env milestones-api migrate
```

```bash
docker run -d --env-file api.env -p 127.0.0.1:3000:3000 milestones-api
```

The image sets `HOST=0.0.0.0` and `PORT=3000`. In production set `ENVIRONMENT=production` and inject `DB_PASSWORD`, `AUTH_NAME_KEY`, `AUTH_OPAQUE_SETUP`, and `AUTH_SETUP_TOKEN` from your secret store. See [Environment Variables](./env.md) for first-administrator setup and proxy configuration.

The [PostgreSQL Compose example](../compose.self-host.postgres.yml) prepares an attachment volume, applies migrations, and starts the server. Supply the production secrets and `WEB_ORIGIN` in the shell or through a Compose environment file, then run `docker compose -f compose.self-host.postgres.yml up -d --build`.

Set `WEB_ORIGIN` to the exact public HTTPS origin, such as `https://milestones.example.com`. Terminate HTTPS at your reverse proxy and forward requests to port `3000`. Preserve the `Origin` header and the `/web/api` prefix so the browser can sign in from that origin. The image sets `WEB_ROOT` to the bundled files at `/usr/local/share/milestones/web`.

Health checks:

| Probe | Path |
| --- | --- |
| Liveness | `GET /health` |
| Readiness | `GET /health/ready` (`503` if PostgreSQL becomes unreachable after startup) |

The server purges expired sessions and sign-in failure records hourly. On `SIGTERM` it stops accepting connections, finishes in-flight requests, stops the purge task and then closes the pool.

## Separate Web Hosting

```bash
pnpm install --frozen-lockfile
PUBLIC_API_URL=https://api.example.com pnpm --filter @milestones/web build
```

Serve `apps/web/dist` from a static host or CDN with a fallback to `index.html` for client-side routes. Forward `/web/api` from the web app's HTTPS origin to Milestones and set `WEB_ORIGIN` to that origin. If `PUBLIC_API_URL` points to a different origin, add the web hostname to `CORS_ALLOWED_ORIGINS` for public API requests.
