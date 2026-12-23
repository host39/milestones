#!/usr/bin/env bash
# Packs `milestones-mcp` for Linux into `target/mcp`, and tries the packed program.
# Linked statically, so one file runs on every x86-64 distribution, old and new.
set -euo pipefail
cd "$(dirname "$0")/.."

target=x86_64-unknown-linux-musl
name=milestones-mcp-linux-x86_64
out=target/mcp

cargo build --release --locked -p milestones-mcp --target "$target"

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/$name"
install -m 755 "${CARGO_TARGET_DIR:-target}/$target/release/milestones-mcp" "$work/$name/"
install -m 644 LICENSE "$work/$name/"
rm -rf -- "$out"
mkdir -p "$out"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")

# From here on as a person would, without anything from the build.
mkdir "$work/try"
cp "$out"/* "$work/try/"
cd "$work/try"
sha256sum --check --quiet "$name.tar.gz.sha256"
tar -xzf "$name.tar.gz"
program="$PWD/$name/milestones-mcp"
if readelf --program-headers "$program" | grep -q INTERP; then
  echo "scripts.package-mcp.not-static" >&2
  exit 1
fi
env -i "$program" --version
hello='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"package","version":"1"}}}'
answer=$(env -i HOME="$work" MILESTONES_MCP_STORE=file "$program" serve <<<"$hello")
if [[ "$answer" != *'"serverInfo"'* ]]; then
  printf 'scripts.package-mcp.no-answer %s\n' "$answer" >&2
  exit 1
fi
