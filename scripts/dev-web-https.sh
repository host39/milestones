#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

run_dir=apps/web/.run
certificate="$run_dir/localhost.pem"
if ! openssl x509 -in "$certificate" -noout -checkend 86400 >/dev/null 2>&1; then
    (
        umask 077
        mkdir -p "$run_dir"
        temporary="$(mktemp -d "$run_dir/https.XXXXXXXX")"
        trap 'rm -r -- "$temporary"' EXIT
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 30 \
            -subj '/CN=localhost' -addext 'subjectAltName=DNS:localhost' \
            -addext 'basicConstraints=critical,CA:FALSE' -addext 'extendedKeyUsage=serverAuth' \
            -keyout "$temporary/key.pem" -out "$temporary/cert.pem"
        cat "$temporary/key.pem" "$temporary/cert.pem" > "$temporary/localhost.pem"
        mv -f -- "$temporary/localhost.pem" "$certificate"
    )
fi

unset HOST PORT
MILESTONES_WEB_HTTPS=1 exec pnpm --filter @milestones/web exec rsbuild dev "$@"
