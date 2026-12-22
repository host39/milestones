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
