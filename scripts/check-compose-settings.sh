#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

fixture=$(mktemp)
trap 'rm -f -- "$fixture"' EXIT
cat > "$fixture" <<'ENV'
DB_PASSWORD=fixture-password
POSTGRES_ADMIN_PASSWORD=fixture-admin-password
AUTH_ENCRYPTION_KEY=<encryption-key>
AUTH_OPAQUE_KEY=<opaque-setup>
AUTH_SETUP_TOKEN=<setup-token>
WEB_ORIGIN=https://milestones.example.invalid
ENV

compose() {
  docker compose --env-file "$fixture" -f deploy/compose.yml config --format json
}

default=$(compose)

# The migrate-only role and external database CA need an operator override.
while IFS= read -r setting; do
  case "$setting" in
    HOST|PORT|WEB_ROOT|DB_SSL_ROOT_CERT|DB_READONLY_USER|DB_READONLY_PASSWORD) continue ;;
  esac
  if ! jq -e --arg setting "$setting" '.services.api.environment | has($setting)' <<< "$default" > /dev/null; then
    echo "Missing API setting in Compose: $setting" >&2
    exit 1
  fi
done < <(
  awk '/^## / {api = /^## API |^## Authentication$/} api && /^\| `[A-Z_]+`/ { split($0, cells, "`"); print cells[2] }' docs/env.md
)

jq -e '
  .networks.default.ipam.config[0].gateway as $gateway
  | .services.postgres.environment as $postgres
  | .services.api.environment
  | .AUTH_TRUSTED_PROXIES == $gateway
    and $postgres.POSTGRES_PASSWORD == "fixture-admin-password"
    and .DB_PASSWORD == "fixture-password"
    and (has("POSTGRES_ADMIN_PASSWORD") | not)
    and .AUTH_LOCKOUT_THRESHOLD == null
    and .AUTH_LOCKOUT_MINUTES == null
    and .AUTH_LOCKOUT_MAX_MINUTES == null
    and .AUTH_IP_FAILURE_LIMIT == null
    and .AUTH_RATE_LIMIT_PER_MINUTE == null
    and .AUTH_SESSION_TTL_DAYS == null
    and .AUTH_SESSION_MAX_DAYS == null
    and .AUTH_MFA == null
    and .AUTH_MFA_KEY == null
    and .AUTH_MFA_KEY_PREVIOUS == null
    and .AUTH_MFA_REQUIRED_ROLES == null
    and .AUTH_MFA_ADMIN_RESET == null
    and .AUDIT_RETENTION_DAYS == null
    and .AI_PROVIDER_CONFIG_FILE == null
    and .AUTH_PUBLIC_URL == .WEB_ORIGIN
    and ([.AUTH_OIDC_NAME, .AUTH_OIDC_NEW_ACCOUNTS, .AUTH_FORWARD_USER_HEADER,
      .AUTH_FORWARD_NAME_HEADER, .AUTH_FORWARD_NEW_ACCOUNTS] | all(. == ""))
' <<< "$default" > /dev/null

cat >> "$fixture" <<'ENV'
MILESTONES_NETWORK_SUBNET=172.31.9.0/24
MILESTONES_NETWORK_GATEWAY=172.31.9.1
AUTH_REGISTRATION=pending
AUTH_LOCKOUT_THRESHOLD=8
AUTH_LOCKOUT_MINUTES=20
AUTH_LOCKOUT_MAX_MINUTES=100
AUTH_IP_FAILURE_LIMIT=37
AUTH_RATE_LIMIT_PER_MINUTE=80
AUTH_SESSION_TTL_DAYS=12
AUTH_SESSION_MAX_DAYS=45
AUTH_MFA=true
AUTH_MFA_KEY=fixture-mfa-key
AUTH_MFA_KEY_PREVIOUS=fixture-previous-mfa-key
AUTH_MFA_REQUIRED_ROLES=administrator
AUTH_MFA_ADMIN_RESET=true
AUDIT_RETENTION_DAYS=120
LOG_LEVEL=warn
AI_PROVIDER_CONFIG_FILE=/run/secrets/milestones-ai.json
ENV

compose | jq -e '
  .networks.default.ipam.config[0] == {"subnet":"172.31.9.0/24","gateway":"172.31.9.1"}
  and (.services.api.environment | .AUTH_TRUSTED_PROXIES == "172.31.9.1"
    and .AUTH_REGISTRATION == "pending"
    and .AUTH_LOCKOUT_THRESHOLD == "8"
    and .AUTH_LOCKOUT_MINUTES == "20"
    and .AUTH_LOCKOUT_MAX_MINUTES == "100"
    and .AUTH_IP_FAILURE_LIMIT == "37"
    and .AUTH_RATE_LIMIT_PER_MINUTE == "80"
    and .AUTH_SESSION_TTL_DAYS == "12"
    and .AUTH_SESSION_MAX_DAYS == "45"
    and .AUTH_MFA == "true"
    and .AUTH_MFA_KEY == "fixture-mfa-key"
    and .AUTH_MFA_KEY_PREVIOUS == "fixture-previous-mfa-key"
    and .AUTH_MFA_REQUIRED_ROLES == "administrator"
    and .AUTH_MFA_ADMIN_RESET == "true"
    and .AUDIT_RETENTION_DAYS == "120"
    and .LOG_LEVEL == "warn"
    and .AI_PROVIDER_CONFIG_FILE == "/run/secrets/milestones-ai.json")
' > /dev/null

for proxies in 192.0.2.3 ""; do
  printf 'AUTH_TRUSTED_PROXIES=%s\n' "$proxies" >> "$fixture"
  compose | jq -e --arg proxies "$proxies" '.services.api.environment.AUTH_TRUSTED_PROXIES == $proxies' > /dev/null
done
