#!/usr/bin/env bash
# Check each installed bundle opens a visible window using an isolated desktop profile.
set -euo pipefail
profile=$(mktemp -d)
trap 'rm -rf -- "$profile"' EXIT
export XDG_CONFIG_HOME="$profile/config" XDG_DATA_HOME="$profile/data" XDG_CACHE_HOME="$profile/cache"
export MESA_SHADER_CACHE_DISABLE=true

xvfb-run -a dbus-run-session -- bash -euo pipefail -c '
  "$1" >"$2" 2>&1 &
  pid=$!
  cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  }
  trap cleanup EXIT
  if ! timeout 25s xdotool search --sync --onlyvisible --name "^Milestones$" >/dev/null; then
    cat "$2"
    exit 1
  fi
' launch "$1" "$profile/launch.log"
