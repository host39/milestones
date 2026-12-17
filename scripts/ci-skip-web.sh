#!/usr/bin/env bash
# Skip browser work only for known backend and Markdown paths.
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

  markdown=false
  while IFS= read -r -d '' path; do
    case "$path" in
      apps/web/*|packages/contracts/ts/*) exit 1 ;;
      *.md) markdown=true ;;
      apps/api/*|packages/core/*|packages/database/*|packages/logger/*|packages/middleware/*) ;;
      packages/contracts/src/*|packages/contracts/Cargo.toml) ;;
      packages/tools/*.rs|packages/tools/Cargo.toml) ;;
      Cargo.toml|Cargo.lock|rust-toolchain.toml|rustfmt.toml|.cargo/config.toml) ;;
      *) exit 1 ;;
    esac
  done < "$paths"
  [[ -z $path ]] || exit 1
  printf 'skip_web=true\ncheck_markdown=%s\n' "$markdown"
)

scope "${1-}" "${2-}" || printf 'skip_web=false\ncheck_markdown=true\n'
