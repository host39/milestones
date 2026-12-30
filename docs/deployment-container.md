# Homelab Deployment

Use Docker Compose v2 on a Linux host. The [image](../apps/api/Dockerfile) uses a scratch runtime. One non-root Rust binary serves the bundled web app and API. [Compose](../deploy/compose.yml) keeps PostgreSQL and attachments on separate local volumes.

If you are moving to the always-encrypted release, follow [Upgrading from an earlier pre-release baseline](#upgrading-from-an-earlier-pre-release-baseline). If you are keeping the same Milestones baseline on an existing PostgreSQL 18 volume, follow [Upgrade PostgreSQL 18 to 19](#upgrade-postgresql-18-to-19).

## First Start

Build the image from the repository root. Store the environment file outside the checkout.

```bash
docker build -f apps/api/Dockerfile -t milestones-api:self-host .
mkdir -p -m 700 "$HOME/.config/milestones"
```

The PostgreSQL container needs read access to `deploy/postgres-init.sql`. If your checkout uses owner-only file permissions, run `chmod a+r deploy/postgres-init.sql` before first start.

If you supply all five secrets in `~/.config/milestones/.env`, skip `setup`. Otherwise, run it once. It creates the file with mode `0600` or appends missing keys to a private file. Omit keys you want generated. Existing entries, including empty values, are left untouched.

```bash
docker run --rm --network none --user "$(id -u):$(id -g)" \
  -v "$HOME/.config/milestones:/config" -w /config milestones-api:self-host setup
```

Open `~/.config/milestones/.env` in a private editor. Add `WEB_ORIGIN=https://milestones.example.com` using your public origin. Compose also uses it as [`AUTH_PUBLIC_URL`](./env.md#authentication), the address that every sign-in is made for. People can sign in only at this address. Keep these values private.

| Setting | Purpose |
| --- | --- |
| `DB_PASSWORD` | Password for the Milestones PostgreSQL role |
| `POSTGRES_ADMIN_PASSWORD` | Separate password for PostgreSQL initialization and administration |
| `AUTH_ENCRYPTION_KEY` | RSAuth key for server-readable fields and server-held vault keys |
| `AUTH_OPAQUE_KEY` | RSAuth server setup for password sign-in |
| `AUTH_SETUP_TOKEN` | First administrator registration token |

Keep both database passwords and the RSAuth keys stable across restarts. Store the RSAuth encryption key in a separate secret backup. The API uses the Milestones role, which can create and update the application schemas. Only the PostgreSQL container receives the administration password. [Environment Variables](./env.md) lists the accepted formats.

Forward that origin through your reverse proxy to `http://127.0.0.1:3000`. Terminate TLS at the proxy, preserve the `Origin` header and request paths, and disable buffering for event streams.

Have the proxy replace `X-Forwarded-For` with the visitor's address at the public edge. For example, with nginx on the Docker host, use `proxy_set_header X-Forwarded-For $remote_addr;`. The Compose bridge uses `172.30.0.1` as its gateway, and `AUTH_TRUSTED_PROXIES` defaults to that exact address. If the API sees the proxy at a different socket address, set `AUTH_TRUSTED_PROXIES` to that address. Keep the published port on loopback and trust only the actual proxy peers. A proxy on a private container network should have a dedicated address and connect directly to the API. Forward-auth identity headers are configured separately with `AUTH_FORWARD_PROXIES`.

The API logs `api.proxy.forwarded-for.untrusted` once if it sees forwarded addresses from an untrusted peer. Check the logged peer against your proxy configuration before adding it. Set `AUTH_TRUSTED_PROXIES=` in the Compose environment file if you intentionally run without a reverse proxy.

```bash
docker compose --env-file "$HOME/.config/milestones/.env" \
  -f deploy/compose.yml up -d
curl -fsS --retry 30 --retry-delay 2 --retry-all-errors http://127.0.0.1:3000/health/ready
```

Open the public origin and enter `AUTH_SETUP_TOKEN` from the private file when prompted to create the first administrator. Keep registration closed for a personal installation.

`GET /health` checks the process. `GET /health/ready` checks PostgreSQL at most once per second and returns HTTP 503 during a database outage. See [Environment Variables](./env.md) for the host port, upload limit and account quota.

The API accepts up to 1,024 connections, with at most 64 per client address. A direct connection counts as soon as it arrives. For a trusted proxy the API allows up to 64 sockets awaiting their first headers, then checks the forwarded client address on every request. It drops excess sockets or returns `429` and closes a reused connection.

Allow 10 seconds to send request headers. Ordinary API requests, OAuth endpoints and static files have 30 seconds to prepare a response. A timeout returns `408`. During a transfer the server closes a connection after 30 seconds without progress. A large download can continue as long as it keeps moving. Receiving a staged encrypted edit or restore and waiting for the assistant have separate time limits.

At the public proxy, cap concurrent requests per visitor at 64 or fewer, including streams on a single HTTP/2 connection. Set a 10-second header timeout and 30-second idle limits for receiving request bodies and sending responses to visitors. Allow at least five minutes for upstream processing. Apply the visitor limits before buffering a request or forwarding its headers. Leave room for large backup files and avoid a total time limit on downloads.

## Browser Sign-In With Authelia

Create the first Milestones administrator before enabling provider sign-in. Add these settings to the same Compose environment file and recreate the API container.

```dotenv
AUTH_METHODS=password,oidc
AUTH_OIDC_ISSUER=https://auth.example.com
AUTH_OIDC_CLIENT_ID=milestones
AUTH_OIDC_NAME=Authelia
AUTH_OIDC_NEW_ACCOUNTS=pending
```

Use the issuer URL exactly as Authelia publishes it. The browser and Android app must be able to reach the issuer, authorization endpoint and token endpoint on the same HTTPS origin. Register a public client using PKCE and the callbacks at your Milestones `WEB_ORIGIN`. If Taskies uses the same Authelia instance, keep its own client alongside the Milestones client.

```yaml
identity_providers:
  oidc:
    cors:
      endpoints: ['token']
      allowed_origins_from_client_redirect_uris: true
    clients:
      - client_id: 'milestones'
        client_name: 'Milestones'
        public: true
        token_endpoint_auth_method: 'none'
        authorization_policy: 'two_factor'
        require_pkce: true
        pkce_challenge_method: 'S256'
        redirect_uris:
          - 'https://milestones.example.com/auth/callback'
          - 'https://milestones.example.com/auth/android/callback'
        scopes: ['openid', 'profile', 'email']
        response_types: ['code']
        grant_types: ['authorization_code']
        id_token_signed_response_alg: 'RS256'
```

A person's first provider sign-in creates a separate Milestones account pending approval unless you set `AUTH_OIDC_NEW_ACCOUNTS=active`. An administrator can approve a pending account in **Settings → Manage Accounts** in a browser. This panel also disables or re-enables access. Disabling ends the account’s active sessions. Complete any second-factor check required by the server before managing accounts. Signing out in Milestones ends its own session. Disable the account in Milestones as well if you revoke access at the provider.

RSAuth identifies accounts by the issuer and subject in the ID token. With the Authelia configuration above, Milestones uses a name based on the provider subject and creates the account without an email address. Authelia serves profile and email claims through its UserInfo endpoint. Milestones currently reads profile hints from the ID token during first sign-in.

On Android, connect to the same Milestones HTTPS origin that you registered. Tap **Sign In With Authelia**, authenticate in the system browser and tap **Return to Milestones**. The HTTPS callback hands the short-lived authorization code back to the app. Android keeps the PKCE verifier and Milestones session in the app.

## Web Forward Auth With Authelia

Enable this mode when Authelia already authenticates visitors through your reverse proxy. Password sign-in remains available with `AUTH_METHODS=password,forward`. To offer only proxy sign-in on the web, set `AUTH_METHODS=forward` and remove `AUTH_OPAQUE_KEY` and the other [password settings](./env.md#authentication). For a local API build, include the Cargo feature `forward`.

```dotenv
WEB_ORIGIN=https://milestones.example.com
AUTH_METHODS=password,forward
AUTH_FORWARD_PROVIDER=authelia
AUTH_FORWARD_PROXIES=172.30.1.2
AUTH_FORWARD_NEW_ACCOUNTS=pending
```

Use the proxy’s actual socket address as seen by Milestones. Put the API and proxy on a private network and remove the API’s published port for this deployment. Only the proxy should be able to connect from an address in `AUTH_FORWARD_PROXIES`. If a gateway rewrites the addresses of multiple services to one shared address, give the proxy a dedicated connection to the API. `AUTH_TRUSTED_PROXIES` controls client-IP reporting separately and does not authorize identity assertions.

The [Caddyfile](../deploy/Caddyfile) sends the portal to `authelia:9091` and Milestones to `api:3000`. It copies `Remote-User` and `Remote-Name` from Authelia only for `POST /web/api/auth/forward/session`.

When configuring another reverse proxy, use the same route order. Strip the identity headers from every incoming request, then set the user and name only from the successful Authelia response on the exchange route. Preserve the request path and `Origin` header. Keep the native API, MCP and OAuth client paths, the Android callback, and the browser live-update stream outside the portal redirect. API and stream requests use Milestones credentials. Android and MCP clients use their own supported sign-in or tokens. The consent page at `/oauth/authorize` stays behind the portal, because a person opens it in the browser.

After Authelia signs you in, select **Sign In with Reverse Proxy** in Milestones. On first setup, review the displayed account and enter the server’s setup token to create the first administrator. Later new accounts wait for approval by default. RSAuth uses `Remote-User` and optional `Remote-Name`. Apply group restrictions in Authelia, and manage roles and approvals in Milestones. RSAuth does not use `Remote-Email` or `Remote-Groups`. A proxy identity creates its own account, so choose either OIDC or forward auth for the same people when you want a single identity.

Signing out in Milestones revokes its session cookie. Ending the Authelia session alone does not revoke a Milestones session. Disable the account in Milestones when you need to revoke access there.

### Use an Existing Traefik Deployment

Load the [Traefik file-provider example](../deploy/traefik.authelia.yml) as dynamic configuration. The example uses Traefik 3.8. Replace both hostnames, point each service at its private upstream, and provide certificates for the two HTTPS origins on the `websecure` entrypoint. Keep `forwardedHeaders.insecure` disabled on the public entrypoint. When another trusted proxy is in front of Traefik, set `forwardedHeaders.trustedIPs` to that proxy’s addresses. Traefik sanitizes forwarded headers at the entrypoint before the ForwardAuth middleware uses them. [Traefik ForwardAuth](https://doc.traefik.io/traefik/reference/routing-configuration/http/middlewares/forwardauth/) and [Authelia’s Traefik guide](https://www.authelia.com/integration/proxies/traefik/) describe these settings.

For browser and Android sign-in with OIDC only, use the [OIDC settings](#browser-sign-in-with-authelia), remove the `milestones-exchange` router, and remove `authelia-browser` from the browser router’s middleware list. Keep `strip-identity` on all routes.

### Use an Existing nginx Deployment

Include the [nginx example](../deploy/nginx.authelia.conf) in the `http` context. It requires the `ngx_http_auth_request_module`. Set both hostnames, certificate paths and private upstreams, and apply the [public proxy limits](#first-start). Set Authelia’s `server.endpoints.authz.auth-request` implementation to `AuthRequest` and configure the cookie domain as described in [Authelia’s nginx guide](https://www.authelia.com/integration/proxies/nginx/). When Authelia asks a visitor to sign in, nginx uses the redirect destination from the authentication subrequest. A Milestones response still reaches the client normally.

For browser and Android sign-in with OIDC only, use the [OIDC settings](#browser-sign-in-with-authelia). Remove the exact `/web/api/auth/forward/session` location and the `auth_request` and `error_page` lines from the browser location. Keep the identity header rules. The exchange path then follows the regular API route and the browser page opens without an Authelia redirect.

### Run Caddy and Authelia With Compose

Use the [optional overlay](../deploy/compose.authelia.yml) with Docker Compose v2.24.4 or newer. It removes the API’s host port. Caddy terminates TLS on the two HTTPS origins and publishes ports 80 and 443. Point both names at this host, allow certificate issuance and apply the [public proxy limits](#first-start). If you already run these services, adapt the Caddyfile to your existing network instead.

Add the forward-auth settings above and these values to the private Compose environment file. Use your own domains and an absolute directory outside the checkout.

```dotenv
AUTHELIA_ORIGIN=https://auth.example.com
AUTHELIA_CONFIG_DIR=/srv/authelia
```

Mount your existing Authelia directory as `/config`. It must contain `configuration.yml` and any local user, secret and storage files it references. Configure the [forward-auth endpoint](https://www.authelia.com/integration/proxies/caddy/), session cookie domain, portal URL and access policy for Milestones. Keep Authelia’s data and Caddy’s certificate storage in separate backups.

The overlay sets both proxy lists to Caddy’s dedicated address `172.30.1.2` and fixes the identity headers to match the Caddyfile. Caddy connects to the two private upstreams directly, including on hosts that configure an outbound proxy for containers. Check that `172.30.1.0/29` is free. If it overlaps another network, adjust the proxy subnet, both static addresses and the environment file together.

Use both files for subsequent Compose updates. Check the merged settings before starting the services. The readiness check now goes through Caddy.

```bash
compose=(docker compose --env-file "$HOME/.config/milestones/.env"
  -f deploy/compose.yml -f deploy/compose.authelia.yml)
"${compose[@]}" config --quiet
"${compose[@]}" up -d
curl -fsS --retry 30 --retry-delay 2 --retry-all-errors https://milestones.example.com/health/ready
```

## Startup and Migrations

Run `setup` only on first installation. Subsequent starts reuse the private file and volumes. With the default `AUTO_MIGRATE=true`, the server checks the embedded RSAuth and Milestones migrations against PostgreSQL and applies pending versions before listening. Incompatible migration history stops startup. The API container has 30 seconds to finish request shutdown and drain RSAuth’s background mail.

The first release starts with fresh PostgreSQL and attachment volumes. Startup applies the pinned RSAuth schema first, then the Milestones migrations. Use `setup` or provide `AUTH_ENCRYPTION_KEY` in the private environment file, then create the first administrator in the browser.

For manual control, set `AUTO_MIGRATE=false` in the environment file. Run the following before starting a new version. In this mode the server checks both schemas without applying migrations.

```bash
docker compose --env-file "$HOME/.config/milestones/.env" \
  -f deploy/compose.yml run --rm api migrate
```

## Account Recovery

Set up [RSAuth mail and the trusted recovery URL](./env.md#authentication) to offer password recovery. A person can add a verified recovery address in web Settings, then use **Forgot Password** to receive a code or link. On Android, the recovery action opens the selected server in the system browser. Complete recovery there. If sign-in requires a second factor, use the web sign-in flow. For an Authelia account, recover the provider credentials through Authelia.

An operator who has verified the person's identity can create an enrollment link with RSAuth's native bearer API. An authorized administrator with any required recent verification calls `POST /api/admin/users/{id}/enroll`. Send the returned enrollment value to the account holder once in a trusted link of the form `https://<server>/auth/enroll#token=<enrollment>`. Keep the token out of logs and shared notes. Issuing the link immediately invalidates the old password, previous enrollment links, sessions, tokens, and sign-in passkeys. The page asks the person to set their own password and shows the retained verified address.

If another account has lost its second factors, `DELETE /api/admin/users/{id}/mfa` is a separate operator action. Enable it with `AUTH_MFA=true` and `AUTH_MFA_ADMIN_RESET=true`. Confirm the account holder’s identity and use a recently verified administrator session. RSAuth applies its configured step-up policy. Include `administrator` in `AUTH_MFA_REQUIRED_ROLES` to require enrollment for password sign-in. Enforce MFA for provider or forwarded sign-in through the provider or proxy. These operations restore sign-in access. Opening device-only planning data after recovery requires a saved unlock method or an unlocked device.

## Active Sessions

Open **Settings** and choose **Active Sessions** in a browser or on Android. Choose **End Session** for one other device, or **End Other Sessions** to keep your current device signed in. Use **Sign Out** to end the current session.

The browser sends the current account ID with each request, and the server checks it against the session cookie. On Android the app checks the selected server and account and sends the current phone’s session to RSAuth.

## Taskies Links

Set `TASKIES_LINKS_ENABLED=true` to connect Taskies and `TASKIES_REFERENCE_WRITES_ENABLED=true` to exchange approved changes, including imported time. Add the exact Taskies web origin to `CORS_ALLOWED_ORIGINS` when you use Taskies in a browser. Sign in to Milestones from Taskies, select the work to pair, and enable time sync on the paired task when you want its Taskies entries displayed in Milestones.

Set `TASKIES_TASK_CREATES_ENABLED=true` to allow selected Taskies records to be copied into an owned Milestones project. Set `TASKIES_TASK_DELETIONS_ENABLED=true` to allow reviewed deletions of paired leaf tasks. Both controls default to off.

The server refuses to start when Taskies writes are enabled without links, or when creation or deletion is enabled without reference writes.

## Account Exports

Use **Settings → Download Backup** from a device with the account unlocked. A device export is separate from the operator’s installation backup. The installation stores encrypted attachment bytes, so copying a file from its volume does not reproduce the original document.

## Backups and Upgrades

From the repository root, run the following in a shell with enough disk space for both volumes. Use the actual Compose project name for your source stack. The command stops the API while it copies the database and attachments and starts the API again when it finishes.

```bash
umask 077
backup="$(mktemp -d "$HOME/milestones-backup.XXXXXXXX")"
bash deploy/installation-backup.sh backup "$HOME/.config/milestones/.env" milestones-self-host "$backup"
```

Check the command succeeded. Keep the dump and full attachment archive, including its hidden installation marker, together in encrypted storage. Keep the matching environment file, including the RSAuth encryption key, in a separate secret backup.

On the recovery machine, check out the matching application version and build or load its `milestones-api:self-host` image. Put the copied environment file outside the checkout with mode `0600`. Use a fresh project name and unused host port and bridge range if another stack is running. Leave the recovery port off the public reverse proxy until you check who has access.

```bash
MILESTONES_API_PORT=13000 MILESTONES_NETWORK_SUBNET=172.31.90.0/24 MILESTONES_NETWORK_GATEWAY=172.31.90.1 \
  bash deploy/installation-backup.sh restore "$HOME/.config/milestones/.env" milestones-recovery "$backup"
curl -fsS --retry 30 --retry-delay 2 --retry-all-errors http://127.0.0.1:13000/health/ready
```

The restore starts PostgreSQL with an empty database and restores the dump and attachment volume before starting the API. Avoid `pg_restore --clean` against a live database because it drops existing objects. A database backup includes the memberships, invitations, sessions, and access tokens that existed when it was taken. The restore command ends restored sessions, access tokens, password enrollment links, and unfinished sign-ins before starting the API. The restore also invalidates existing credentials for connected apps and devices. Reconnect them after signing in. Review restored memberships and invitations, and disconnect clients that should stay disconnected before putting the recovered service back online.

The restore also starts new histories for RSAuth sharing and each encrypted space. This lets a returning device recognize the restore even after other devices have made changes. When restoring manually, keep the restored API stopped. Run this once against the recovery project after loading the dump to start the new histories and end all restored sessions and tokens.

```bash
docker compose --env-file "$HOME/.config/milestones/.env" -p milestones-recovery -f deploy/compose.yml \
  run --rm --no-deps --pull never -T api finish-restore
```

Use the restored instance to sign in, open a project, and download an attachment before switching the public origin to it.

If the source stack used the Milestones login as its PostgreSQL superuser, use this backup and restore procedure with a fresh project to set up the separate roles. PostgreSQL runs the initialization SQL when the destination data volume is empty.

### Upgrading from an earlier pre-release baseline

The always-encrypted release and the RSAuth `12f1797` upgrade each require a fresh pre-release PostgreSQL baseline and attachment volume. On your existing installation, download planning backups for the accounts you want to move. Keep its volumes, image tag or Git revision, and installation backup together for recovery with that same version.

Start the new release under a fresh Compose project name with unused volumes. Set up and sign in to each account, then import its planning backup from Settings on a device. Check the restored planning records and files, and recreate the sharing invitations they need before routing public traffic to the new stack.

For upgrades within the same baseline and PostgreSQL major version, keep the current image tag or Git revision and take a backup first. Build the new API image and stop the API container. If automatic migration is disabled, run `docker compose run --rm api migrate` with the same environment file and project options. Start the new image and check readiness and sign-in. Roll back with the saved version and its matching backup if the upgrade fails.

### Upgrade PostgreSQL 18 to 19

Use the [installation backup and restore commands](#backups-and-upgrades) to move the database and attachments into a new Compose project with fresh volumes. Keep the Milestones schema, API image and deployment secrets the same during the database upgrade.

1. Close public access and stop other writers before taking a fresh installation backup. Run `installation-backup.sh backup` with the PostgreSQL 18 checkout and the existing project name. The script restarts the source API when it finishes. After verifying the backup, keep public access closed and run `docker compose down` with the original environment file, project name and PostgreSQL 18 Compose file. Use `down` without `--volumes` to release the network and retain both named volumes.
2. Run `installation-backup.sh restore` from the PostgreSQL 19 checkout. Use the same environment file, a new project name, and the backup directory containing both the dump and attachment archive. Check `/health/ready` over loopback. Give only the operator access through the reverse proxy at the original `AUTH_PUBLIC_URL` to sign in, open an existing project and download an attachment before reopening public access.
3. To roll back before reopening writes, run `docker compose down` without `--volumes` using the new project name, environment file and PostgreSQL 19 Compose file. Start the original PostgreSQL 18 project with its saved Compose file, API image and environment. Once clients write to PostgreSQL 19, returning to the original volumes would lose the new writes.

For the root `docker-compose.yml` development database, stop writers and take a custom-format `pg_dump` from the old project. Stop its database service to free port `5432`. Start PostgreSQL 19 under a new project name and restore the dump into its fresh volume with `pg_restore --exit-on-error --single-transaction`. Use the installation procedure above for a hosted stack with attachments.
