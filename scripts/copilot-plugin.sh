#!/usr/bin/env bash
# Build the isolated Copilot module and source manifest, without changing the web build.
set -euo pipefail

output="$(realpath -m "${1:?Usage: copilot-plugin.sh OUTPUT_DIRECTORY}")"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
mkdir -p "$output"
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:+$CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS }--cfg getrandom_backend=\"custom\""
cargo build --locked --profile plugin --target wasm32-unknown-unknown -p milestones-copilot
cp "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/plugin/milestones_copilot.wasm" "$output/milestones.wasm"
node scripts/copilot-plugin.mjs "$output"
