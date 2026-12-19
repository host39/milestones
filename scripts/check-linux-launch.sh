#!/usr/bin/env bash
# Check each installed bundle opens a visible window using an isolated desktop profile.
set -euo pipefail
profile=$(mktemp -d)
export XDG_CONFIG_HOME="$profile/config" XDG_DATA_HOME="$profile/data" XDG_CACHE_HOME="$profile/cache"
"$1" >"$profile/launch.log" 2>&1 &
pid=$!
cleanup() {
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  rm -rf -- "$profile"
}
trap cleanup EXIT
if ! timeout 25s xdotool search --sync --onlyvisible --name '^Milestones$' >/dev/null; then
  cat "$profile/launch.log"
  exit 1
fi
