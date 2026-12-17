#!/usr/bin/env bash
set -euo pipefail

script="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/ci-skip-web.sh"
real_git=$(command -v git)
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT

git init -q --initial-branch=main "$fixture"
cd -- "$fixture"
git config user.name 'CI scope fixture'
git config user.email 'ci-scope@example.test'
git config commit.gpgsign false
git config core.hooksPath /dev/null
git config diff.renames true

save() {
  git add -A
  git commit -qm "$1"
}

check() {
  local label=$1 skip_web=$2 actual expected markdown=${5-}
  if [[ -z $markdown ]]; then
    if [[ $skip_web == true ]]; then markdown=false; else markdown=true; fi
  fi
  printf -v expected 'skip_web=%s\ncheck_markdown=%s' "$skip_web" "$markdown"
  actual=$(bash "$script" "$3" "$4")
  if [[ $actual != "$expected" ]]; then
    printf '%s\nExpected:\n%s\nActual:\n%s\n' "$label" "$expected" "$actual" >&2
    exit 1
  fi
}

mkdir -p apps/api 'apps/web/src' packages/contracts/ts/generated
printf 'backend\n' > apps/api/base.rs
printf 'frontend\n' > 'apps/web/src/old source.ts'
printf 'export type Item = string;\n' > packages/contracts/ts/generated/Item.ts
save 'Fixture baseline'
base=$(git rev-parse HEAD)

printf 'new backend\n' > apps/api/$'space and\nnewline.rs'
save 'API-only change'
check 'API-only pull request' true pull_request "$base"
check 'API-only push' true push "$base"
check 'manual dispatch' false workflow_dispatch "$base"
check 'unknown event' false schedule "$base"
check 'missing base' false pull_request ''
check 'revision expression is not an event SHA' false pull_request HEAD
check 'zero push base' false push 0000000000000000000000000000000000000000
check 'unusable history' false push 1111111111111111111111111111111111111111
check 'empty diff' false pull_request "$(git rev-parse HEAD)"
other=$(git commit-tree "$(git write-tree)" -m 'Unrelated history')
check 'base is not an ancestor' false push "$other"

base=$(git rev-parse HEAD)
printf '# API notes\n' > apps/api/README.md
printf 'another backend change\n' >> apps/api/base.rs
save 'API code and Markdown'
check 'API Markdown keeps Markdown gate only' true pull_request "$base" true

base=$(git rev-parse HEAD)
mkdir -p packages/tools/src packages/tools/tests
printf '[package]\nname = "tools"\n' > packages/tools/Cargo.toml
printf 'pub struct Tool;\n' > packages/tools/src/lib.rs
printf '#[test]\nfn reads() {}\n' > packages/tools/tests/read.rs
save 'Rust-only tools crate'
check 'Rust-only tools pull request' true pull_request "$base"
check 'Rust-only tools push' true push "$base"

base=$(git rev-parse HEAD)
printf 'unknown tools input\n' > packages/tools/new-input.txt
save 'Unknown tools input'
check 'unknown tools path runs full checks' false pull_request "$base"

for path in package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.json apps/web/package.json packages/contracts/package.json; do
  base=$(git rev-parse HEAD)
  printf 'dependency input\n' > "$path"
  save "Dependency input: $path"
  check "$path pull request" false pull_request "$base"
  check "$path push" false push "$base"
done

base=$(git rev-parse HEAD)
mkdir -p packages/contracts/src
printf 'pub struct Item;\n' > packages/contracts/src/item.rs
save 'Rust contract source'
check 'Rust-only contract changes keep the generation gate' true pull_request "$base"

base=$(git rev-parse HEAD)
printf 'export type Item = number;\n' > packages/contracts/ts/generated/Item.ts
save 'Updated generated binding'
check 'generated-only push' false push "$base"

base=$(git rev-parse HEAD)
printf 'export type New = string;\n' > packages/contracts/ts/generated/New.ts
save 'Added generated binding'
check 'added generated binding' false pull_request "$base"

base=$(git rev-parse HEAD)
git rm -q packages/contracts/ts/generated/New.ts
save 'Removed generated binding'
check 'removed generated binding' false push "$base"

mkdir bin
cat > bin/git <<'SHIM'
#!/usr/bin/env bash
if [[ $1 == diff ]]; then
  printf 'apps/api/base.rs\0'
  exit 1
fi
exec "$REAL_GIT" "$@"
SHIM
chmod +x bin/git
PATH="$PWD/bin:$PATH" REAL_GIT="$real_git" check 'failed Git diff' false push "$base"

base=$(git rev-parse HEAD)
printf 'contract runtime\n' > packages/contracts/ts/index.ts
save 'Handwritten TypeScript contract'
check 'handwritten TypeScript' false pull_request "$base"

base=$(git rev-parse HEAD)
printf 'backend change\n' >> apps/api/base.rs
printf 'web change\n' > apps/web/src/$'space and\nnewline.ts'
save 'Mixed application change'
check 'mixed API and frontend' false pull_request "$base"

base=$(git rev-parse HEAD)
git mv 'apps/web/src/old source.ts' 'apps/api/renamed source.ts'
save 'Move frontend file into backend'
check 'rename includes old frontend path' false pull_request "$base"

base=$(git rev-parse HEAD)
printf 'unclassified\n' > 'unknown path'
save 'Unknown path'
check 'unknown path' false push "$base"
