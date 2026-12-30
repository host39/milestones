# Environment Variables

`make setup` creates the local environment files when they are missing. Run `make api-env` to create just the API file with fresh authentication secrets.

| App | Sample | Target |
| --- | --- | --- |
| API | `apps/api/.env.sample` | `apps/api/.env.local` |
| Web | `apps/web/.env.example` | `apps/web/.env.local` |

Rust binaries read the process environment only. `scripts/with-env.sh <file> <command>` loads a file first (variables already set in the shell win), which is how `make dev`, `make migrate`, and the database tests use `apps/api/.env.local`.

Invalid or missing variables stop the process with a dotted key and every offending name, for example `api.config.env.invalid ENVIRONMENT, PORT`.

## API (`apps/api/.env.local`)

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `ENVIRONMENT` | Yes | none | `local`, `development`, `staging`, or `production` |
| `HOST` | No | `127.0.0.1` | Bind address (`0.0.0.0` in containers) |
| `PORT` | No | `3000` | HTTP port |
| `LOG_LEVEL` | No | `info` | `debug`, `info`, `warn`, or `error` |
| `CORS_ALLOWED_ORIGINS` | No | none | Comma-separated exact origins with scheme, host, and optional non-default port, such as `https://app.example.com:8443` or `tauri://localhost`. The `local` environment also allows HTTP on `localhost` and `127.0.0.1` |
| `WEB_ORIGIN` | No | unset | Exact HTTPS origin for the browser API, for example `https://app.example.com` |
| `WEB_ROOT` | No | `/usr/local/share/milestones/web` in the container, unset otherwise | Absolute path to the directory containing the built web app and its `index.html`. Read by the long-running `server` |
| `HABITS_API_ORIGIN` | No | unset | Exact HTTPS origin of the Habits API. Enables Habits links in the hosted Milestones web app |
| `HABITS_WEB_ORIGIN` | No | same as `HABITS_API_ORIGIN` | Exact HTTPS origin of the Habits web app for habit links |
| `AUTO_MIGRATE` | No | `true` | Apply pending PostgreSQL migrations before listening. Set `false` to require an up-to-date database and migrate manually |
| `AUTH_ACCESS_TOKENS` | No | `false` | Allow personal access tokens and serve [MCP](./mcp.md) at `/mcp`. With `WEB_ORIGIN`, clients can also sign in with OAuth. Each account still turns MCP on for itself |
| `AUTH_ACCESS_TOKENS_END_ON_FACTOR_CHANGE` | No | `true` | End personal access tokens when an authenticator or security key changes. With access tokens enabled, set `false` to let each person decide during the change |
| `AUDIT_RETENTION_DAYS` | No | `90` | Days to keep the security audit and the log of MCP changes, from 1 to 3650 |
| `TASKIES_REFERENCE_WRITES_ENABLED` | No | `false` | With Taskies links enabled, accept exact-sequence reciprocal references, one-off completion updates, recurring summaries, title and note edits, representable date and priority changes, and imported time for selected tasks and subtasks |
| `TASKIES_TASK_CREATES_ENABLED` | No | `false` | With Taskies links and reference writes enabled, allow creating one explicitly selected Taskies task in the caller's chosen Milestones project |
| `TASKIES_TASK_DELETIONS_ENABLED` | No | `false` | With Taskies links and reference writes enabled, allow exact deletion proof and revision-checked removal of reviewed linked leaf tasks |
| `TASKIES_LINKS_ENABLED` | No | `false` | Allow Taskies previews for accounts that the server may open. Requests use a bearer session and `X-Taskies-Link: 1`. Writes need the additional settings above |
| `DB_HOST` | Yes | none | Postgres host |
| `DB_PORT` | Yes | none | Postgres port |
| `DB_NAME` | Yes | none | Postgres database name |
| `DB_USER` | Yes | none | Postgres username |
| `DB_PASSWORD` | Yes | none | Postgres password (inject from your secret store outside `local`) |
| `DB_SSL` | No | off for `local`, on elsewhere | `true` or `false`; overrides the default |
| `DB_SSL_ROOT_CERT` | No | bundled Mozilla roots | PEM file with the CA that signed the server certificate (for example a cloud provider bundle) |
| `DB_READONLY_USER` | No | none | Must be `readonly` when set; used by `make migrate` to create the role |
| `DB_READONLY_PASSWORD` | No | none | Password for the readonly role; `make migrate` skips the role when both readonly variables are unset |
| `ATTACHMENT_OWNER_MAX_BYTES` | No | unset | Live and reserved attachment bytes per owner. Leave blank for no account quota |
| `SEALED_OWNER_MAX_BYTES` | No | `134217728` | Encrypted record bytes across all spaces owned by the account, including key IDs |
| `ATTACHMENT_STORAGE_ROOT` | No | unset | Absolute path to dedicated private local storage for task and subtask files on Unix |
| `ATTACHMENT_MAX_BYTES` | No | `26214400` | Maximum bytes per file, 25 MiB by default. Accepts integers from 1 through 9007199254740991 |
| `AI_PROVIDER_CONFIG_FILE` | No | unset | Path to the operator-managed [AI provider file](#ai-provider) |

With SSL on, connections use `verify-full`: the certificate must chain to a trusted root and match `DB_HOST`.

The [homelab Compose deployment](./deployment-container.md) uses `MILESTONES_API_PORT` for the host loopback port (default `3000`). Its PostgreSQL service initializes the `milestones` database as `postgres` using `POSTGRES_ADMIN_PASSWORD`. It creates a separate `milestones` login for the API using `DB_PASSWORD`.

Put API and authentication settings in the same private file you pass to Compose with `--env-file`. The base stack sets `ENVIRONMENT`, `HOST`, `PORT`, `WEB_ROOT`, `DB_HOST`, `DB_PORT`, `DB_NAME`, `DB_USER`, `DB_SSL`, and `ATTACHMENT_STORAGE_ROOT` to its image or service defaults. Change those through a deployment override if you are changing the stack itself. For an external PostgreSQL server with a private CA, mount the CA and set `DB_SSL_ROOT_CERT` in that override. The `DB_READONLY_USER` and `DB_READONLY_PASSWORD` settings apply to the standalone migration command.

The bridge defaults to `MILESTONES_NETWORK_SUBNET=172.30.0.0/24` and `MILESTONES_NETWORK_GATEWAY=172.30.0.1`. Set both to unused addresses for a second stack on the same host. Compose uses the gateway as its default `AUTH_TRUSTED_PROXIES` value. An explicit empty value disables trust.

## AI Provider

Leave `AI_PROVIDER_CONFIG_FILE` unset to hide Ask AI on both web and Android. To enable it, create a private JSON file and set this variable to its path. Restart the API after changing the file.

```json
{
  "provider": "openai",
  "model": "gpt-4.1-mini",
  "apiKey": "replace-with-your-provider-key"
}
```

For `openai` or `anthropic`, supply the model and API key. Milestones uses the provider’s official endpoint. For `openai-compatible`, supply the model and an `endpoint` such as `https://assistant.example.com/v1`. The compatible endpoint may omit `apiKey` if it does not require credentials. HTTP requires a literal private or loopback address and a keyless provider. An invalid file stops startup and names the setting to check without logging its contents.

Keep the file outside Git and the web root. Make it readable only by the API operator or service account. Milestones backups exclude this file. Store it separately if you need to restore the configuration.

For Docker Compose, set `MILESTONES_AI_FILE` to an absolute path outside the checkout in the private environment file. Add a read-only bind mount and the in-container file path in your deployment override:

```yaml
services:
  api:
    environment:
      AI_PROVIDER_CONFIG_FILE: /run/secrets/milestones-ai.json
    volumes:
      - ${MILESTONES_AI_FILE:?Set MILESTONES_AI_FILE to a file outside the checkout}:/run/secrets/milestones-ai.json:ro
```

The server sends one prompt at a time per signed-in account to the configured provider. A second prompt from another device waits for the first response to finish. The client displays the destination and sends the confirmed prompt. On a project page, **Send With Project** also sends the project title, status, progress counts, and up to ten top-level task titles and statuses. For active projects it also shares the count of unfinished top-level tasks due before today in UTC. On a goal page, **Send With Goal** shares the goal title and counts of open, in-progress, and completed unarchived projects. In task details, **Send With Task** shares the current task’s saved title, status, start date, and due date. **Send With View** shares the view title, layout, and saved filter. Temporary filters stay in Milestones. Project owners can exclude a project from its Ask AI panel on web or Android. Excluded project details stay out of project, task, and view turns and out of goal project counts. The device saves the exclusion in its encrypted project records and keeps existing exclusions when restoring the same project IDs. **Send Prompt** sends only the text. Drafting a goal, project, or task title opens an editable creation form after review. The item is created when you confirm it in that form. The configured key and provider usage are shared by the instance. Use a dedicated provider credential with a provider-side budget.

## Attachment Storage

Set `ATTACHMENT_STORAGE_ROOT` on a long-running Unix API server to enable file routes. Use a dedicated persistent local filesystem that supports hard links and directory locking. The API publishes uploads with a hard link that cannot overwrite an existing file. It locks the directory for exclusive use and rejects group or other access. It can create the final directory with owner-only permissions when its parent exists and is writable. Leave the variable unset to disable file routes.

The API binds an initially empty storage root to the database's persistent installation identity. It rejects a root bound to a different installation or a nonempty root without its marker. Keep the database, its installation identity and the storage directory together in backups. Use a fresh root with a fresh pre-1.0 database baseline.

The upload limit applies to a single file. Devices upload ciphertext with a small allowance for the encryption overhead. Oversized files return HTTP `413`. Pending uploads count against the owner’s allocated storage. The server reserves a declared length before receipt and increases the reservation as bytes arrive when the length is unknown.

The encrypted record quota counts the stored base64url payload and key ID in bytes. When an operator lowers it below current use, the account can still sync, export, delete and reduce its existing records. Increases over the limit return `422 SEALED_QUOTA_EXCEEDED`.

The API stages large encrypted edits and backup imports up to 128 MiB in private temporary files. It stages up to 16 accounts and processes up to two restores at a time. When attachment storage is disabled, use a writable `/tmp` mount for the API user.

## Migration binary

The migration command reads the `DB_*` variables above, plus the optional `LOG_LEVEL` (defaults to `info`).

An exact CORS origin includes the scheme, hostname, and any non-default port. Use lowercase hostnames and omit credentials, paths, queries, and fragments. A hostname or suffix rule allows either HTTP or HTTPS on any port for the matching hosts.

## Authentication

Milestones uses rsauth with PostgreSQL and OPAQUE password sign-in in every environment. Startup and the explicit `migrate` command use the same embedded migrations. RSAuth runs first. With `AUTO_MIGRATE=false`, startup verifies both schemas without modifying them.

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `AUTH_METHODS` | No | `password` | Add `oidc` for [browser sign-in through an identity provider](./deployment-container.md#browser-sign-in-with-authelia). Add `forward` for [web reverse-proxy sign-in](./deployment-container.md#web-forward-auth-with-authelia). The container includes both features. Local Cargo builds require the respective `oidc` or `forward` feature |
| `AUTH_PUBLIC_URL` | With password or `oidc` | `WEB_ORIGIN` in Compose, none otherwise | The address that clients call the API at, for example `https://app.example.com`. Every sign-in is made for this address, so nobody can sign in at another one. It must equal `WEB_ORIGIN` when that is set. Plain `http` works for loopback addresses only |
| `AUTH_OIDC_ISSUER` | With `oidc` | none | Provider's published issuer URL |
| `AUTH_OIDC_CLIENT_ID` | With `oidc` | none | Public client ID registered with the provider |
| `AUTH_OIDC_NAME` | No | `OpenID Connect` | Provider name displayed on the sign-in page |
| `AUTH_OIDC_NEW_ACCOUNTS` | No | `pending` | First sign-in waits for approval. `active` permits immediate use |
| `AUTH_FORWARD_PROVIDER` | With `forward` | none | Stable provider name. Keep it unchanged so the same proxy users retain their Milestones accounts |
| `AUTH_FORWARD_PROXIES` | With `forward` | none | One to sixteen addresses or CIDR ranges for the direct reverse proxy peers. Set only addresses controlled by the proxy |
| `AUTH_FORWARD_USER_HEADER` | No | `Remote-User` | Trusted header containing the stable proxy-user identity |
| `AUTH_FORWARD_NAME_HEADER` | No | `Remote-Name` | Trusted optional header that sets a new account’s display name |
| `AUTH_FORWARD_NEW_ACCOUNTS` | No | `pending` | First sign-in waits for administrator approval. `active` permits immediate use |
| `AUTH_REGISTRATION` | No | `off` | Self-registration after first-run setup. `pending` requires administrator approval and `open` permits immediate sign-in |
| `AUTH_OPAQUE_KEY` | With `password` | none | rsauth's OPAQUE server setup, beginning with `opaque-v1:`. Keep it stable across deployments |
| `AUTH_OPAQUE_KEY_PREVIOUS` | No | none | The old OPAQUE setup during a coordinated rotation |
| `AUTH_PASSWORD_MIN_LENGTH` | No | `15` | Minimum length of a new password. RSAuth accepts 8 to 64 and publishes the policy to clients |
| `AUTH_OPAQUE_ENROLL_HOURS` | No | `72` | Lifetime of an administrator-issued enrollment link in hours |
| `AUTH_ENCRYPTION_KEY` | Yes | none | 32 random bytes encoded as unpadded base64url. RSAuth uses this key to seal server-readable fields and to hold copies of account keys when authorized. Back it up separately from the database |
| `AUTH_ENCRYPTION_KEY_PREVIOUS` | No | none | The old key during rotation. Run `server reseal` after all instances have the new key, and keep it available for older backups |
| `AUTH_SETUP_TOKEN` | Yes | none | Private token for first-administrator registration. Use a random value with at least 16 characters and no whitespace |
| `AUTH_SESSION_TTL_DAYS` | No | `30` | Idle lifetime of an RSAuth session |
| `AUTH_SESSION_MAX_DAYS` | No | `90` | Maximum age of an RSAuth session |
| `AUTH_TRUSTED_PROXIES` | No | empty outside Compose | Comma-separated IP addresses or CIDR ranges of proxies trusted to supply `X-Forwarded-For`. Set only peers you control |
| `AUTH_LOCKOUT_THRESHOLD` | No | `5` | Failed sign-in attempts within the failure window before the account locks |
| `AUTH_LOCKOUT_MINUTES` | No | `15` | First account lockout in minutes |
| `AUTH_LOCKOUT_MAX_MINUTES` | No | `60` | Maximum lockout in minutes as repeated lockouts double in length |
| `AUTH_IP_FAILURE_LIMIT` | No | `30` | Failed sign-in attempts per client IP within the failure window |
| `AUTH_RATE_LIMIT_PER_MINUTE` | No | `60` | Public auth requests per client IP per minute, including bursts up to this value |
| `AUTH_PASSWORD_RECOVERY_URL` | For password recovery mail | none | The same-origin `https://your-milestones-host/auth/recover` page. Requires `password,email` in `AUTH_METHODS` and an RSAuth mailer |
| `AUTH_MFA` | No | `false` | Enable RSAuth authenticator and recovery codes for password sign-in on the web |
| `AUTH_MFA_KEY` | With MFA | none | 32 random bytes in base64url. Keep it in the server secret store and back it up separately |
| `AUTH_MFA_KEY_PREVIOUS` | No | none | Previous MFA key during rotation |
| `AUTH_MFA_REQUIRED_ROLES` | No | none | Comma-separated roles that must enroll a second factor. Confirm that those accounts can use the web flow |
| `AUTH_MFA_ADMIN_RESET` | No | `false` | Allow an active administrator to reset another account's second factors under RSAuth's configured step-up policy |
| `AUTH_EMAIL_LINK_URL` | With `email` | none | Trusted email-link destination required by RSAuth's email method |
| `AUTH_EMAIL_CAPTCHA` | No | `true` | Require an ALTCHA challenge for email sign-in and password-recovery requests |
| `AUTH_EMAIL_SECRET` | With `email` | none | At least 32 bytes of random text. Keep it in the server secret store and share it across instances |
| `AUTH_EMAIL_SECRET_PREVIOUS` | No | none | Prior email secret during rotation |
| `AUTH_PRODUCT_NAME` | No | none | Product name used in messages from RSAuth |
| `AUTH_EMAIL_NEW_ACCOUNTS` | No | `off` | Whether email sign-in can create accounts at the provider. Keep it off for deployments using mail only for recovery |
| `AUTH_EMAIL_TTL_MINUTES` | No | `15` | Lifetime of a code and link |
| `AUTH_EMAIL_PER_HOUR` | No | `5` | Requests per mailbox per hour |
| `AUTH_EMAIL_IP_PER_HOUR` | No | `30` | Requests per address per hour on each instance |
| `AUTH_SMTP_URL` | To deliver mail | none | SMTP over TLS or required STARTTLS. Store the URL and its credentials as secrets |
| `AUTH_SMTP_FROM` | With SMTP | none | Sender address |
| `AUTH_SMTP_REPLY_TO` | No | none | Reply address |
| `AUTH_SMTP_TIMEOUT_SECONDS` | No | `10` | SMTP timeout |
| `AUTH_SMTP_CHECK` | No | `false` | Connect to the SMTP server at startup to validate the configuration |
| `AUTH_SMTP_ALLOW_PLAIN` | No | `false` | Permit a loopback mail catcher in local development |
| `AUTH_SMTP_LOG` | No | `false` | Log only mail metadata in local development. It cannot deliver a usable code or link |

The self-host image includes RSAuth mail support. For a local server with mail, build with Cargo feature `mail`. Password recovery sends a code or link only to a verified account address. It resets the sign-in password through RSAuth. If the account uses end-to-end encryption, opening the existing data still requires a device or another unlock method.

`server reseal` rotates server-readable fields. The Milestones columns are `public.sealed_members.invited_as` for pending invitation handles, `public.security_audit.peer_address` for audit peer addresses, and `public.mcp_actions.undo` for MCP undo data. The command keeps audit event IDs, actors, timestamps, and outcomes intact.

The server refuses to start when an `AUTH_*` setting has no effect, for example one of a sign-in method that is off. The error names it. Without `password`, remove `AUTH_OPAQUE_KEY`, `AUTH_REGISTRATION` and the `AUTH_LOCKOUT_*` settings.

The pinned RSAuth revision changes the pre-release database baseline. Test it with a fresh PostgreSQL database and a fresh storage root. The server verifies the installed migration checksums at startup.

The pinned rsauth provider uses a 15-minute failure window. Account lockouts are shared through PostgreSQL. The two per-IP limits are kept in memory by each API instance, and its native and browser routes share those limits.

`make api-env` creates `apps/api/.env.local` with owner-only permissions on Unix and leaves an existing file intact. Use development secrets for local work. For a deployment, set `AUTH_PUBLIC_URL` and supply the required auth secrets from your secret store.

Inject deployment secrets from your secret store. Keep the OPAQUE setup and server encryption key identical across API instances and include them in your secure backups. Losing them can prevent password sign-in or make stored display names unreadable. Give the setup token only to the operator who creates the first administrator.

`GET /api/auth/setup` reports whether first-run setup is needed. Create the first administrator with the [rsauth OPAQUE registration flow](https://github.com/atb00ker/rsauth/blob/12f1797cb9300590af40ed2509aa66a38b1f2b4a/docs/integration.md#16-opaque-password-authentication), supplying `AUTH_SETUP_TOKEN` at registration finish. Use a bearer session with `GET /api/auth/me` to read the current account or `POST /api/auth/logout` to revoke the session. Health and documentation routes remain public at `/`, `/health`, `/health/ready`, `/doc`, and `/ui`.

Set `WEB_ORIGIN` to the web app's public HTTPS origin. Forward that origin to the container's HTTP port. Preserve the route prefix and the `Origin` header. Browser sign-in sets a Secure, HttpOnly, SameSite=Lax session cookie. It stays after the browser or desktop app closes, for at most `AUTH_SESSION_MAX_DAYS`. Signing out or an expired RSAuth session ends it sooner. Browser writes require the configured origin and the `X-Milestones-CSRF: 1` header. Leave `WEB_ORIGIN` unset to disable the browser API.

To enable Habits links, set `HABITS_API_ORIGIN` to the `AUTH_PUBLIC_URL` of the Habits server and add the Milestones
`WEB_ORIGIN` to the Habits server's `CORS_ALLOWED_ORIGINS`. Set `HABITS_WEB_ORIGIN` if Habits
serves its web app from another origin. Milestones signs in directly to Habits with RSAuth
password sign-in and keeps the separate session in memory. The integration currently supports
Habits accounts that can sign in without a second factor. Only the habit reference is saved
with the task. The completion summary is read from Habits.

## Web (`apps/web/.env.local`)

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `PUBLIC_API_URL` | No | `http://localhost:3000` | Base URL for public API requests from the browser (inlined at build time). The bundled image builds with an empty value to use the same origin |
