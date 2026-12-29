#!/usr/bin/env bash
# Verify the shipped Caddy routing using disposable Authelia and PostgreSQL accounts.
set -euo pipefail
umask 077

cd "$(dirname "$0")/.."
fixture=$(mktemp -d)
project="milestones-authelia-smoke-$(basename "$fixture" | tr '[:upper:].' '[:lower:]-')"
image=${MILESTONES_SMOKE_API_IMAGE:-milestones-api:self-host}
export MILESTONES_SMOKE_API_IMAGE=$image
export AUTH_METHODS=password,oidc,forward
export AUTH_ACCESS_TOKENS=true
POSTGRES_ADMIN_PASSWORD=$(openssl rand -hex 32)
export POSTGRES_ADMIN_PASSWORD
export WEB_ORIGIN=https://milestones.example.test
export AUTHELIA_ORIGIN=https://auth.example.test
export AUTHELIA_CONFIG_DIR="$fixture/authelia"
export AUTH_OIDC_ISSUER=$AUTHELIA_ORIGIN
export AUTH_OIDC_CLIENT_ID=milestones
export AUTH_OIDC_NAME=Authelia
export AUTH_OIDC_NEW_ACCOUNTS=active
started=false

compose() {
  docker compose --env-file "$fixture/.env" --project-name "$project" \
    -f deploy/compose.yml -f deploy/compose.authelia.yml -f "$fixture/compose.yml" "$@"
}
cleanup() {
  local status=$?
  if [[ $started == true ]]; then
    if (( status != 0 )); then
      compose ps >&2 || true
      compose logs --no-log-prefix --no-color --tail 8 api postgres |
        sed -E 's!postgres(ql)?://[^[:space:]"]+!postgres://[redacted]!g' >&2 || true
    fi
    compose down --volumes --timeout 5 || status=1
  fi
  rm -rf -- "$fixture"
  return "$status"
}
trap cleanup EXIT

docker run --rm --network none --user "$(id -u):$(id -g)" \
  -v "$fixture:/config" -w /config "$image" setup
mkdir "$AUTHELIA_CONFIG_DIR"
install -m 0644 deploy/postgres-init.sql "$fixture/postgres-init.sql"
{
  printf '{\n\tlocal_certs\n}\n\n'
  cat deploy/Caddyfile
} > "$fixture/Caddyfile"
# Fixture-only certificate authority and loopback port. Use the shipped proxy routes.
cat > "$fixture/compose.yml" <<EOF_COMPOSE
services:
  api:
    image: "$image"
    environment:
      SSL_CERT_FILE: /fixture-ca.crt
      NO_PROXY: auth.example.test
    volumes:
      - "$fixture/root.crt:/fixture-ca.crt:ro"
  postgres:
    volumes:
      - "$fixture/postgres-init.sql:/docker-entrypoint-initdb.d/10-milestones.sql:ro"
  authelia:
    environment:
      PUID: "$(id -u)"
      PGID: "$(id -g)"
  caddy:
    networks:
      proxy:
        aliases: [auth.example.test]
    ports: !override
      - "127.0.0.1::443"
    volumes:
      - "$fixture/Caddyfile:/etc/caddy/Caddyfile:ro"
EOF_COMPOSE

auth_image=$(compose config --format json | jq -er .services.authelia.image)
password=$(openssl rand -hex 24)
digest=$(docker run --rm --network none "$auth_image" authelia crypto hash generate argon2 \
  --password "$password" | sed -n 's/^Digest: //p')
[[ $digest == \$argon2id\$* ]]
oidc_signing_key=$(openssl genpkey -quiet -algorithm RSA -pkeyopt rsa_keygen_bits:2048 | sed 's/^/          /')
cat > "$AUTHELIA_CONFIG_DIR/users.yml" <<EOF_USERS
users:
  fixture-member:
    displayname: Fixture Member
    password: '$digest'
    email: member@example.test
    groups: [planners]
  fixture-visitor:
    displayname: Fixture Visitor
    password: '$digest'
    email: visitor@example.test
    groups: [visitors]
EOF_USERS
cat > "$AUTHELIA_CONFIG_DIR/configuration.yml" <<EOF_AUTHELIA
server:
  address: tcp://0.0.0.0:9091/
identity_validation:
  reset_password:
    jwt_secret: $(openssl rand -hex 32)
authentication_backend:
  file:
    path: /config/users.yml
access_control:
  default_policy: deny
  rules:
    - domain: milestones.example.test
      subject: group:planners
      policy: one_factor
session:
  secret: $(openssl rand -hex 32)
  cookies:
    - domain: example.test
      authelia_url: $AUTHELIA_ORIGIN
      default_redirection_url: $WEB_ORIGIN
storage:
  encryption_key: $(openssl rand -hex 32)
  local:
    path: /config/db.sqlite3
notifier:
  filesystem:
    filename: /config/notification.txt
identity_providers:
  oidc:
    hmac_secret: $(openssl rand -hex 32)
    jwks:
      - algorithm: RS256
        use: sig
        key: |
$oidc_signing_key
    cors:
      endpoints: [token]
      allowed_origins_from_client_redirect_uris: true
    clients:
      - client_id: milestones
        client_name: Milestones
        public: true
        token_endpoint_auth_method: none
        authorization_policy: one_factor
        consent_mode: implicit
        require_pkce: true
        pkce_challenge_method: S256
        redirect_uris: [$WEB_ORIGIN/auth/callback]
        scopes: [openid, profile, email]
        response_types: [code]
        grant_types: [authorization_code]
        id_token_signed_response_alg: RS256
EOF_AUTHELIA

started=true
touch "$fixture/root.crt"
compose up --detach --no-build --wait --wait-timeout 90 authelia caddy
port=$(compose port caddy 443)
for _ in {1..15}; do
  if compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt > "$fixture/root.crt" 2>/dev/null; then
    break
  fi
  sleep 1
done
[[ -s "$fixture/root.crt" ]]
chmod 0644 "$fixture/root.crt"
compose up --detach --no-build --wait --wait-timeout 90
request() {
  curl --noproxy '*' --silent --show-error --max-time 10 --cacert "$fixture/root.crt" \
    --connect-to "milestones.example.test:443:$port" --connect-to "auth.example.test:443:$port" "$@"
}
request --fail --retry 10 --retry-all-errors --retry-delay 1 "$AUTHELIA_ORIGIN/api/health" >/dev/null
request --fail --retry 5 --retry-all-errors --retry-delay 1 "$WEB_ORIGIN/health/ready" | jq -e '.database == "up"' >/dev/null

provider_sign_in() {
  jq -n --arg username "$1" --arg password "$password" --arg target "$WEB_ORIGIN/" \
    '{$username, $password, targetURL:$target, keepMeLoggedIn:false}' |
    request --fail --cookie-jar "$2" -H "Origin: $AUTHELIA_ORIGIN" \
      -H "Referer: $AUTHELIA_ORIGIN/" -H 'Content-Type: application/json' \
      --data-binary @- "$AUTHELIA_ORIGIN/api/firstfactor" |
    jq -e '.status == "OK"' >/dev/null
}

browser_write=(-H "Origin: $WEB_ORIGIN" -H 'X-Milestones-CSRF: 1')
visitor="$fixture/visitor-cookies"
provider_sign_in fixture-visitor "$visitor"
status=$(request --cookie "$visitor" "${browser_write[@]}" -X POST \
  -o /dev/null -w '%{http_code}' "$WEB_ORIGIN/web/api/auth/forward/session")
[[ $status == 403 ]]

cookies="$fixture/member-cookies"
provider_sign_in fixture-member "$cookies"
owner=$(request --fail --cookie "$cookies" --cookie-jar "$cookies" "${browser_write[@]}" \
  -X POST "$WEB_ORIGIN/web/api/auth/forward/session" |
  jq -er '.data.user | select(.displayName == "Fixture Member" and .pending == true) | .id')
setup_token=$(sed -n 's/^AUTH_SETUP_TOKEN=//p' "$fixture/.env")
[[ -n $setup_token ]]
jq -n --arg setupToken "$setup_token" '{$setupToken}' |
  request --fail --cookie "$cookies" "${browser_write[@]}" -H 'Content-Type: application/json' \
    -H "X-Milestones-Owner: $owner" --data-binary @- "$WEB_ORIGIN/web/api/auth/forward/setup" |
  jq -e --arg owner "$owner" '.data | .id == $owner and .role == "administrator" and .pending == false' >/dev/null

request --fail --cookie "$cookies" "$WEB_ORIGIN/web/api/auth/me" |
  jq -e --arg owner "$owner" '.data | .id == $owner and .displayName == "Fixture Member"' >/dev/null
request --fail --cookie "$cookies" "${browser_write[@]}" -X POST "$WEB_ORIGIN/web/api/auth/logout"
status=$(request -o /dev/null -w '%{http_code}' --cookie "$cookies" "$WEB_ORIGIN/web/api/auth/me")
[[ $status == 401 ]]
printf 'Verified the Authelia group policy, Milestones setup and session revocation.\n'

browser_home="$fixture/browser"
mkdir -p "$browser_home/.pki/nssdb"
certutil -N --empty-password -d "sql:$browser_home/.pki/nssdb"
certutil -A -d "sql:$browser_home/.pki/nssdb" -n 'Milestones fixture CA' \
  -t 'C,,' -i "$fixture/root.crt"
npm install --prefix "$fixture/browser-client" --no-audit --no-fund --no-package-lock --ignore-scripts \
  playwright-core@1.66.1
mkdir "$fixture/mcp-client"
cp scripts/fixtures/mcp-sdk/package{,-lock}.json "$fixture/mcp-client/"
npm ci --prefix "$fixture/mcp-client" --no-audit --no-fund --ignore-scripts
browser=$(command -v google-chrome || command -v chromium)
provider_sign_in fixture-member "$fixture/browser-cookies"
HOME="$browser_home" NODE_PATH="$fixture/browser-client/node_modules:$fixture/mcp-client/node_modules" \
  node scripts/check-compose-authelia-browser.cjs "$browser" "${port##*:}" "$owner" \
    "$fixture/browser-cookies" "$fixture/root.crt"
