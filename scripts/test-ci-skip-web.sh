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
  local label=$1 actual expected skip_web=true skip_rust=true markdown=${5-false}
  case "$2" in
    web) skip_web=false ;;
    rust) skip_rust=false ;;
    native) ;;
    docs) markdown=true ;;
    all) skip_web=false; skip_rust=false; markdown=true ;;
    *) return 1 ;;
  esac
  printf -v expected 'skip_web=%s\nskip_rust=%s\ncheck_markdown=%s' "$skip_web" "$skip_rust" "$markdown"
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
check 'API-only pull request' rust pull_request "$base"
check 'API-only push' rust push "$base"
check 'manual dispatch' all workflow_dispatch "$base"
check 'unknown event' all schedule "$base"
check 'missing base' all pull_request ''
check 'revision expression is not an event SHA' all pull_request HEAD
check 'zero push base' all push 0000000000000000000000000000000000000000
check 'unusable history' all push 1111111111111111111111111111111111111111
check 'empty diff' all pull_request "$(git rev-parse HEAD)"
other=$(git commit-tree "$(git write-tree)" -m 'Unrelated history')
check 'base is not an ancestor' all push "$other"

base=$(git rev-parse HEAD)
printf '# API notes\n' > apps/api/README.md
printf 'another backend change\n' >> apps/api/base.rs
save 'API code and Markdown'
check 'API Markdown enables Markdown alongside Rust' rust pull_request "$base" true

base=$(git rev-parse HEAD)
printf 'services: {}\n' > compose.self-host.postgres.yml
save 'Self-host settings only'
check 'homelab Compose pull request' rust pull_request "$base"
check 'homelab Compose push' rust push "$base"

base=$(git rev-parse HEAD)
mkdir -p apps/web/public
printf 'self.addEventListener("install", () => {});\n' > apps/web/public/service-worker.js
printf 'frontend change\n' >> 'apps/web/src/old source.ts'
save 'Web and PWA source'
check 'web source pull request' web pull_request "$base"
check 'web source push' web push "$base"

base=$(git rev-parse HEAD)
mkdir -p docs
printf '# Operator Notes\n' > docs/operator.md
save 'Documentation only'
check 'docs pull request' docs pull_request "$base"
check 'docs push' docs push "$base"

base=$(git rev-parse HEAD)
mkdir -p apps/apk packages/native/src
printf '{}\n' > apps/apk/tauri.conf.json
printf 'pub struct Bridge;\n' > packages/native/src/lib.rs
save 'Android and shared native sources'
check 'Android and native pull request' native pull_request "$base"
check 'Android and native push' native push "$base"

base=$(git rev-parse HEAD)
printf 'another frontend change\n' >> 'apps/web/src/old source.ts'
printf 'pub struct Second;\n' >> packages/native/src/lib.rs
printf 'apk:\n' > native.mk
save 'Mixed native and web changes'
check 'mixed native and web pull request' web pull_request "$base"
check 'mixed native and web push' web push "$base"

base=$(git rev-parse HEAD)
printf '# Native build\n' >> native.mk
save 'Native build target change'
check 'native makefile only' native pull_request "$base"

base=$(git rev-parse HEAD)
printf 'another backend change\n' >> apps/api/base.rs
printf '{}\n' >> apps/apk/tauri.conf.json
save 'Mixed native and API sources'
check 'mixed native and API keeps all checks' all pull_request "$base"

base=$(git rev-parse HEAD)
mkdir -p packages/tools/src packages/tools/tests
printf '[package]\nname = "tools"\n' > packages/tools/Cargo.toml
printf 'pub struct Tool;\n' > packages/tools/src/lib.rs
printf '#[test]\nfn reads() {}\n' > packages/tools/tests/read.rs
save 'Rust-only tools crate'
check 'Rust-only tools pull request' rust pull_request "$base"
check 'Rust-only tools push' rust push "$base"

base=$(git rev-parse HEAD)
printf 'unknown tools input\n' > packages/tools/new-input.txt
save 'Unknown tools input'
check 'unknown tools path runs full checks' all pull_request "$base"

for path in package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.json apps/web/package.json \
  apps/web/rsbuild.config.ts apps/apk/package.json packages/contracts/package.json; do
  base=$(git rev-parse HEAD)
  printf 'dependency input\n' > "$path"
  save "Dependency input: $path"
  check "$path pull request" all pull_request "$base"
  check "$path push" all push "$base"
done

base=$(git rev-parse HEAD)
mkdir -p packages/contracts/src
printf 'pub struct Item;\n' > packages/contracts/src/item.rs
save 'Rust contract source'
check 'Rust-only contract changes keep the generation gate' rust pull_request "$base"

base=$(git rev-parse HEAD)
printf 'export type Item = number;\n' > packages/contracts/ts/generated/Item.ts
save 'Updated generated binding'
check 'generated-only push' all push "$base"

base=$(git rev-parse HEAD)
printf 'export type New = string;\n' > packages/contracts/ts/generated/New.ts
save 'Added generated binding'
check 'added generated binding' all pull_request "$base"

base=$(git rev-parse HEAD)
git rm -q packages/contracts/ts/generated/New.ts
save 'Removed generated binding'
check 'removed generated binding' all push "$base"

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
PATH="$PWD/bin:$PATH" REAL_GIT="$real_git" check 'failed Git diff' all push "$base"

base=$(git rev-parse HEAD)
printf 'contract runtime\n' > packages/contracts/ts/index.ts
save 'Handwritten TypeScript contract'
check 'handwritten TypeScript' all pull_request "$base"

base=$(git rev-parse HEAD)
printf 'backend change\n' >> apps/api/base.rs
printf 'web change\n' > apps/web/src/$'space and\nnewline.ts'
save 'Mixed application change'
check 'mixed API and frontend' all pull_request "$base"

base=$(git rev-parse HEAD)
git mv 'apps/web/src/old source.ts' 'apps/api/renamed source.ts'
save 'Move frontend file into backend'
check 'rename includes old frontend path' all pull_request "$base"

base=$(git rev-parse HEAD)
printf 'unclassified\n' > 'unknown path'
save 'Unknown path'
check 'unknown path' all push "$base"
