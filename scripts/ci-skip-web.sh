#!/usr/bin/env bash
# Skip a gate only for known inputs. Unknown paths or changes across API and app code run both gates.
scope() (
  case "$1" in
    pull_request|push) ;;
    *) exit 1 ;;
  esac

  base=$2
  [[ $base =~ ^[0-9a-f]{40}$ ]] || exit 1
  git merge-base --is-ancestor "$base" HEAD 2>/dev/null || exit 1

  paths=$(mktemp) || exit 1
  trap 'rm -f -- "$paths"' EXIT
  git diff --name-only -z --no-renames "$base" HEAD -- > "$paths" || exit 1
  [[ -s $paths ]] || exit 1

  group=
  markdown=false
  while IFS= read -r -d '' path; do
    [[ $path != *.md ]] || markdown=true
    case "$path" in
      packages/contracts/ts/*|*/package.json) exit 1 ;;
      apps/web/src/*|apps/web/public/*|apps/web/tests/*|apps/web/playwright.config.ts) next=web ;;
      *.md) continue ;;
      apps/apk/*|apps/dap/*|apps/ios/*|packages/native/*|native.mk) next=native ;;
      apps/api/*|packages/core/*|packages/database/*|packages/logger/*|packages/middleware/*) next=rust ;;
      compose.self-host.postgres.yml) next=rust ;;
      packages/contracts/src/*|packages/contracts/Cargo.toml|packages/tools/*.rs|packages/tools/Cargo.toml) next=rust ;;
      Cargo.toml|Cargo.lock|rust-toolchain.toml|rustfmt.toml|.cargo/config.toml) next=rust ;;
      *) exit 1 ;;
    esac
    case "$group:$next" in
      ":$next"|"$next:$next") group=$next ;;
      web:native|native:web) group=web ;;
      *) exit 1 ;;
    esac
  done < "$paths"
  [[ -z $path ]] || exit 1

  skip_web=true
  skip_rust=true
  case "$group" in
    web) skip_web=false ;;
    rust) skip_rust=false ;;
  esac
  printf 'skip_web=%s\nskip_rust=%s\ncheck_markdown=%s\n' "$skip_web" "$skip_rust" "$markdown"
)

scope "${1-}" "${2-}" || printf 'skip_web=false\nskip_rust=false\ncheck_markdown=true\n'
