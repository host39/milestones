#!/usr/bin/env bash
set -euo pipefail
script="$(cd "$(dirname "$0")" && pwd)/ci-scope.sh"
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
cd "$fixture"
git init -q
git config user.name 'Scope test'
git config user.email 'scope@example.test'
git config commit.gpgsign false

commit() {
  git add -A
  git commit -qm fixture
}
expect() {
  local actual
  actual=$(bash "$script" "$1" "$2" | cut -d= -f2 | paste -sd ' ')
  if [[ "$actual" != "$3" ]]; then
    printf 'Expected rust, web, markdown and image flags %s, got %s\n' "$3" "$actual" >&2
    exit 1
  fi
}

mkdir -p apps/api apps/web/src packages/contracts
touch README.md
commit
base=$(git rev-parse HEAD)
full='true true true true'
expect workflow_dispatch "$base" "$full"
expect push invalid "$full"
expect pull_request "$base" "$full"
touch apps/api/server.rs
commit
expect pull_request "$base" 'true false false false'
git mv apps/api/server.rs apps/web/src/page.tsx
commit
expect push HEAD "$full"
expect push "$(git rev-parse HEAD^)" 'true true false false'
git rm -q apps/web/src/page.tsx
commit
expect push "$(git rev-parse HEAD^)" 'false true false false'
touch packages/contracts/schema.rs
commit
expect push "$(git rev-parse HEAD^)" 'true true false false'
mkdir -p packages/wasm/ts
touch packages/wasm/ts/index.ts
commit
expect push "$(git rev-parse HEAD^)" 'true true false false'
touch apps/api/Dockerfile
commit
expect push "$(git rev-parse HEAD^)" 'true false false true'
touch 'new notes.md'
commit
expect push "$(git rev-parse HEAD^)" 'false false true false'
touch Cargo.lock
commit
expect push "$(git rev-parse HEAD^)" 'true false false true'
mkdir -p apps/apk apps/dca apps/dmg apps/exe packages/native/src packages/tools/src
touch apps/{apk,dca,dmg,exe}/tauri.conf.json packages/native/src/lib.rs native.mk
commit
expect push "$(git rev-parse HEAD^)" 'false false false false'
mkdir -p deploy
touch deploy/compose.yml packages/tools/src/lib.rs
commit
expect push "$(git rev-parse HEAD^)" 'true false false false'
touch packages/tools/Cargo.toml
commit
expect push "$(git rev-parse HEAD^)" 'true false false true'
touch packages/tools/input.txt
commit
expect push "$(git rev-parse HEAD^)" "$full"
touch unknown
commit
expect push "$(git rev-parse HEAD^)" "$full"
