#!/usr/bin/env bash
# Print true only when the checked-out commit has a known, backend-only diff.
backend_only() (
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

  while IFS= read -r -d '' path; do
    case "$path" in
      apps/api/*|packages/core/*|packages/database/*|packages/logger/*|packages/middleware/*) ;;
      packages/contracts/src/*|packages/contracts/ts/generated/*.ts|packages/contracts/Cargo.toml) ;;
      Cargo.toml|Cargo.lock|rust-toolchain.toml|rustfmt.toml|.cargo/config.toml) ;;
      *) exit 1 ;;
    esac
  done < "$paths"
  [[ -z $path ]]
)

if backend_only "${1-}" "${2-}"; then
  printf 'true\n'
else
  printf 'false\n'
fi
