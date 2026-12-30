#!/bin/sh
# Compiles milestones-wasm and generates its JavaScript into packages/wasm/pkg (git-ignored). The
# wasm-bindgen CLI must match the version in Cargo.toml; `make tools` installs it. The image builds
# with it on Alpine, which has no Bash.
set -eu

cd "$(dirname "$0")/../../.."
cargo build --locked -p milestones-wasm --target wasm32-unknown-unknown --profile wasm
wasm-bindgen --target web --remove-name-section --remove-producers-section \
  --out-dir packages/wasm/pkg \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm/milestones_wasm.wasm"

# The upstream browser key store imports its own package entry point. Build the matching glue
# alongside our module. Milestones runs vault standing and every planning operation in its module.
rsauth=$(cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown \
  | tr ',' '\n' | sed -n 's|^"manifest_path":"\(.*\)/crates/rsauth/Cargo.toml"$|\1|p')
test -n "$rsauth"
root=$(pwd)
case ${CARGO_TARGET_DIR:-target} in
  /*) target=$CARGO_TARGET_DIR ;;
  *) target="$root/${CARGO_TARGET_DIR:-target}" ;;
esac
# Cargo can reuse an identically versioned workspace artifact across RSAuth checkouts.
target="$target/rsauth-vault-wasm/${rsauth##*/}"
CARGO_PROFILE_RELEASE_STRIP=false cargo build --locked --manifest-path "$rsauth/Cargo.toml" \
  -p rsauth-vault-wasm --target wasm32-unknown-unknown --target-dir "$target" --release
wasm-bindgen --target web --remove-name-section --remove-producers-section \
  --out-dir packages/wasm/pkg/rsauth \
  "$target/wasm32-unknown-unknown/release/rsauth_vault_wasm.wasm"
