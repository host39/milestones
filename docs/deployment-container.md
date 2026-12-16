# Container Deployment

[`apps/api/Dockerfile`](../apps/api/Dockerfile) builds a small Debian image with two binaries: `server` (the API) and `migrate` (migrations + readonly grants). The web app is a static bundle served separately.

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
docker run -d --env-file api.env -p 3000:3000 milestones-api
```

The image sets `HOST=0.0.0.0` and `PORT=3000`. In production set `ENVIRONMENT=production` and inject `DB_PASSWORD`, `AUTH_NAME_KEY`, `AUTH_OPAQUE_SETUP`, and `AUTH_SETUP_TOKEN` from your secret store. See [Environment Variables](./env.md) for first-administrator setup and proxy configuration.

Health checks:

| Probe | Path |
| --- | --- |
| Liveness | `GET /health` |
| Readiness | `GET /health/ready` (`503` if PostgreSQL becomes unreachable after startup) |

The server purges expired sessions and sign-in failure records hourly. On `SIGTERM` it stops accepting connections, finishes in-flight requests, stops the purge task and then closes the pool.

## Web App

```bash
pnpm install --frozen-lockfile
PUBLIC_API_URL=https://api.example.com pnpm --filter @milestones/web build
```

Serve `apps/web/dist` from any static host or CDN with a fallback to `index.html` for client-side routes, and list the web hostname in the API's `CORS_ALLOWED_ORIGINS`.
