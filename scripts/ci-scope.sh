#!/usr/bin/env bash
# Only skip checks for positively identified paths. Include both sides of renames.
set -eu

classify() (
  case "$1" in
    push|pull_request) ;;
    *) return 1 ;;
  esac
  [[ "$2" =~ ^[0-9a-f]{40}$ ]] || return 1
  git merge-base --is-ancestor "$2" HEAD 2>/dev/null || return 1

  paths=$(mktemp) || return 1
  trap 'rm -f -- "$paths"' EXIT
  git diff --no-renames --name-only -z "$2" HEAD -- > "$paths" || return 1
  [[ -s "$paths" ]] || return 1
  rust=false web=false markdown=false image=false
  while IFS= read -r -d '' path; do
    case "$path" in
      *.md) markdown=true ;;
      # `mcp.yml` runs it.
      scripts/package-mcp.sh) ;;
      # `native.yml` and `desktop.yml` check and build the Tauri apps.
      apps/apk/*|apps/dca/*|apps/dmg/*|apps/exe/*|packages/native/*|native.mk) ;;
      apps/api/Dockerfile|.dockerignore|apps/api/src/bin/*|packages/database/migrations/*|packages/database/build.rs|\
      Cargo.lock|Cargo.toml|rust-toolchain.toml|.cargo/*|apps/api/Cargo.toml|apps/mcp/Cargo.toml|packages/*/Cargo.toml)
        rust=true image=true
        [[ ! "$path" =~ ^packages/(contracts|wasm)/ ]] || web=true ;;
      apps/web/*) web=true ;;
      apps/api/*|apps/mcp/*|apps/copilot/*|scripts/copilot-plugin.*|packages/core/*|packages/database/*|packages/logger/*|packages/middleware/*|\
      packages/planning/*|packages/backup/*|packages/device/*|packages/client/*)
        rust=true ;;
      rustfmt.toml|deploy/compose.yml|packages/tools/src/*|packages/tools/tests/*) rust=true ;;
      packages/contracts/*|packages/wasm/*) rust=true web=true ;;
      *) return 1 ;;
    esac
  done < "$paths"
  printf 'rust=%s\nweb=%s\nmarkdown=%s\nimage=%s\n' "$rust" "$web" "$markdown" "$image"
)

classify "${1-}" "${2-}" || printf 'rust=true\nweb=true\nmarkdown=true\nimage=true\n'
