#!/usr/bin/env bash
set -euo pipefail
umask 077
if [[ $# -gt 1 || ($# -eq 1 && "$1" != --mail-policy) ]]; then
  echo 'Usage: bash scripts/check-recovery.sh [--mail-policy]' >&2
  exit 1
fi
cd "$(dirname "${BASH_SOURCE[0]}")/.."

api="${RECOVERY_TEST_API:-target/debug/server}"
web="${RECOVERY_TEST_WEB:-apps/web/dist}"
if [[ ! -x "$api" || ! -f "$web/index.html" ]]; then
  echo 'Build the server with --features mail and build the web app before running recovery conformance.' >&2
  exit 1
fi
api="$(realpath "$api")"
web="$(realpath "$web")"
if ! mailpit="$(command -v "${MAILPIT_BIN:-mailpit}")"; then
  echo 'Install Mailpit or set MAILPIT_BIN before running recovery conformance.' >&2
  exit 1
fi
for command in initdb pg_ctl; do
  if ! command -v "$command" >/dev/null; then
    echo 'Put PostgreSQL server tools on PATH before running recovery conformance.' >&2
    exit 1
  fi
done

work="$(mktemp -d "${TMPDIR:-/tmp}/milestones-recovery.XXXXXXXX")"
api_pid=
mail_pid=
proxy_pid=
cleanup() {
  for pid in "$proxy_pid" "$api_pid" "$mail_pid"; do
    if [[ -n "$pid" ]]; then
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
    fi
  done
  if [[ -f "$work/db/postmaster.pid" ]]; then
    env -i PATH="$PATH" pg_ctl -D "$work/db" -m immediate -w stop >/dev/null || return 1
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT

wait_http() {
  local pid="$1" url="$2"
  shift 2
  for _ in {1..100}; do
    kill -0 "$pid" 2>/dev/null || break
    if curl --noproxy '*' -fs --max-time 1 "$@" "$url" >/dev/null; then return; fi
    sleep .1
  done
  echo "Recovery fixture did not start at $url" >&2
  return 1
}

read -r api_port web_port inbox_port smtp_port db_port < <(node --input-type=module <<'JS'
import { createServer } from 'node:net';
import { once } from 'node:events';

const sockets = await Promise.all(Array.from({ length: 5 }, async () => {
  const server = createServer().listen(0, '127.0.0.1');
  await once(server, 'listening');
  return server;
}));
console.log(sockets.map(server => server.address().port).join(' '));
for (const server of sockets) server.close();
JS
)
origin="https://127.0.0.1:$web_port"
mailbox="http://127.0.0.1:$inbox_port"
(cd "$work" && env -i PATH="$PATH" "$api" setup)
setup="$(sed -n 's/^AUTH_SETUP_TOKEN=//p' "$work/.env")"
db_password="$(sed -n 's/^DB_PASSWORD=//p' "$work/.env")"

printf '%s\n' "$db_password" >"$work/db.password"
env -i PATH="$PATH" initdb -D "$work/db" -U postgres --encoding=UTF8 --no-locale --auth-local=reject \
  --auth-host=scram-sha-256 --pwfile="$work/db.password" >/dev/null
env -i PATH="$PATH" pg_ctl -D "$work/db" -l "$work/db.log" \
  -o "-h 127.0.0.1 -p $db_port -c unix_socket_directories=" -w start >/dev/null

env -i PATH="$PATH" TMPDIR="$work" "$mailpit" --disable-version-check --quiet \
  --listen "127.0.0.1:$inbox_port" --smtp "127.0.0.1:$smtp_port" >"$work/mailpit.log" 2>&1 &
mail_pid=$!
wait_http "$mail_pid" "$mailbox/readyz"

start_api() {
  local methods="$1"
  shift
  env -i PATH="$PATH" TMPDIR="$work" ENVIRONMENT=local HOST=127.0.0.1 PORT="$api_port" \
    LOG_LEVEL=error WEB_ROOT="$web" DB_HOST=127.0.0.1 DB_PORT="$db_port" DB_NAME=postgres DB_USER=postgres \
    WEB_ORIGIN="$origin" AUTH_PUBLIC_URL="$origin" AUTH_METHODS="$methods" AUTH_REGISTRATION=off \
    "$@" bash scripts/with-env.sh "$work/.env" "$api" >"$work/api.log" 2>&1 &
  api_pid=$!
  if ! wait_http "$api_pid" "http://127.0.0.1:$api_port/health/ready"; then
    cat "$work/api.log" >&2
    exit 1
  fi
}

mail_policy=()
if [[ ${1:-} == --mail-policy ]]; then
  mail_policy=(AUTH_EMAIL_TTL_MINUTES=1 AUTH_EMAIL_PER_HOUR=2)
fi
start_api password,email "${mail_policy[@]}" AUTH_EMAIL_LINK_URL="$origin/auth/email" \
  AUTH_PASSWORD_RECOVERY_URL="$origin/auth/recover" AUTH_EMAIL_SECRET="$(openssl rand -hex 32)" \
  AUTH_SMTP_FROM="milestones@example.test" AUTH_SMTP_URL="smtp://127.0.0.1:$smtp_port" \
  AUTH_SMTP_ALLOW_PLAIN=true AUTH_SMTP_CHECK=true

openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=127.0.0.1' \
  -addext 'subjectAltName=IP:127.0.0.1' -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
certificate_pin="$(openssl x509 -in "$work/cert.pem" -pubkey -noout |
  openssl pkey -pubin -outform DER | openssl dgst -sha256 -binary | openssl base64 -A)"
env -i PATH="$PATH" node --input-type=module - "$work" "$api_port" "$web_port" <<'JS' &
import { readFileSync } from 'node:fs';
import { request as forward } from 'node:http';
import { createServer } from 'node:https';

const [, , directory, apiPort, webPort] = process.argv;
const key = readFileSync(`${directory}/key.pem`);
const cert = readFileSync(`${directory}/cert.pem`);
createServer({ key, cert }, (request, response) => {
  const upstream = forward({
    host: '127.0.0.1',
    port: apiPort,
    method: request.method,
    path: request.url,
    headers: request.headers,
  }, (reply) => {
    response.writeHead(reply.statusCode, reply.headers);
    reply.pipe(response);
  });
  upstream.on('error', () => {
    if (!response.headersSent) response.writeHead(502);
    response.end();
  });
  response.on('close', () => upstream.destroy());
  request.pipe(upstream);
}).listen(Number(webPort), '127.0.0.1');
JS
proxy_pid=$!
wait_http "$proxy_pid" "$origin/health/ready" --cacert "$work/cert.pem"

run_case() {
  MILESTONES_RECOVERY_CERTIFICATE="$certificate_pin" MILESTONES_RECOVERY_ORIGIN="$origin" \
    MILESTONES_RECOVERY_MAILBOX="$mailbox" MILESTONES_RECOVERY_SETUP="$setup" \
    pnpm --filter @milestones/web exec playwright test --config playwright.recovery.config.ts \
    --output "$work/test-results" "$@"
}

if [[ ${1:-} == --mail-policy ]]; then
  run_case recovery.live.ts --grep @mail-policy
  exit
fi
run_case recovery.live.ts --grep-invert @mail-policy
kill "$api_pid"
wait "$api_pid"
api_pid=
start_api password
run_case recovery-disabled.live.ts
