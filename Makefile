.PHONY: help install mcp update update-latest api-env setup dev dev-api dev-web dev-web-https run-api run-web-api migrate seed migrations contracts wasm tools test audit check build clean

.DEFAULT_GOAL := help

API_ENV := apps/api/.env.local
WITH_API_ENV := bash scripts/with-env.sh $(API_ENV)
# The CLI must match the crate version pinned in Cargo.toml.
WASM_BINDGEN := $(shell sed -n 's/^wasm-bindgen = "=\(.*\)"/\1/p' Cargo.toml)
CONTRACTS_TS := packages/contracts/ts/generated

help:
	@echo "Targets:"
	@echo "  install        Install pnpm and Cargo dependencies"
	@echo "  update         Update dependencies within semver ranges"
	@echo "  update-latest  Update pnpm dependencies to latest stable (Cargo: see README)"
	@echo "  api-env        Create the local API env with fresh authentication secrets"
	@echo "  setup          Install, create env, start Postgres, migrate, seed"
	@echo "  dev            Start Postgres, then run API (:3000) + web (https://localhost:4000)"
	@echo "  dev-api        Start Postgres, then run the API only"
	@echo "  dev-web        Run the HTTP web dev server for Tauri"
	@echo "  dev-web-https  Run the HTTPS web dev server with the API proxy"
	@echo "  migrate        Apply migrations + readonly grants"
	@echo "  seed           Apply local SQL seed files"
	@echo "  migrations     Scaffold a migration pair (name=<name>)"
	@echo "  contracts      Regenerate TypeScript bindings from Rust contracts"
	@echo "  wasm           Build the engine of encrypted accounts for the web app"
	@echo "  tools          Install the wasm32 target and the matching wasm-bindgen CLI"
	@echo "  mcp            Package milestones-mcp for Linux (needs musl-tools)"
	@echo "  test           Rust and TypeScript unit tests"
	@echo "  audit          Dependency advisories, licenses, and sources (needs cargo-deny and the network)"
	@echo "  check          Format, lint, type-check, test, and check dependency boundaries"
	@echo "  build          Release API binaries + production web bundle"
	@if [ -f native.mk ]; then \
		echo "  desktop        Build the Linux desktop app (.deb, AppImage) into packages/native/target"; \
		echo "  dmg            Build the macOS disk image (on a Mac)"; \
		echo "  exe            Build the Windows installer (on Windows)"; \
		echo "  apk            Build the Android debug APK (needs the Android SDK and NDK, apps/apk/README.md)"; \
		echo "  native-check   rustfmt, clippy, and tests of the Tauri apps (needs WebKitGTK)"; \
		echo "  dev-desktop    Run the desktop app against the web dev server (:4000)"; \
	fi
	@echo "  clean          Wipe build output, dependencies, and the database volume"

install:
	pnpm install
	cargo fetch

update:
	pnpm update
	cargo update

update-latest:
	pnpm update-latest
	cargo update

api-env:
	@cargo run --locked -q -p milestones-api --example init_env

setup: install api-env wasm
	cp -n apps/web/.env.example apps/web/.env.local 2>/dev/null || true
	pnpm db:start
	$(MAKE) --no-print-directory migrate
	$(MAKE) --no-print-directory seed

dev:
	pnpm db:start
	$(MAKE) --no-print-directory -j 2 run-web-api dev-web-https

dev-api:
	pnpm db:start
	$(MAKE) --no-print-directory run-api

dev-web:
	pnpm --filter @milestones/web dev

dev-web-https:
	bash scripts/dev-web-https.sh

run-api:
	bash scripts/dev-api.sh

run-web-api:
	HOST=127.0.0.1 PORT=3000 WEB_ORIGIN=https://localhost:4000 bash scripts/dev-api.sh

migrate:
	$(WITH_API_ENV) cargo run -q -p milestones-database --bin migrate

seed:
	$(WITH_API_ENV) cargo run -q -p milestones-database --bin seed

migrations:
	bash packages/database/scripts/generate-migration.sh $(name)

contracts:
	rm -rf $(CONTRACTS_TS)
	cargo test -q -p milestones-contracts export_bindings

wasm:
	pnpm --filter @milestones/wasm build

tools:
	rustup target add wasm32-unknown-unknown
	cargo install wasm-bindgen-cli --version $(WASM_BINDGEN) --locked

mcp:
	rustup target add x86_64-unknown-linux-musl
	bash scripts/package-mcp.sh

test: wasm
	cargo test --workspace
	pnpm test

check: wasm
	cargo fmt --all
	pnpm check:fix:all
	pnpm check:markdown:fix
	pnpm check:egress
	cargo clippy --workspace --all-targets --all-features -- -D warnings
	cargo clippy -p milestones-api --all-targets --no-default-features -- -D warnings
	bash scripts/lint-rust-imports.sh
	pnpm type-check
	$(MAKE) --no-print-directory test
	pnpm boundaries

# The Security workflow runs the same checks; `deny.toml` holds the rules.
audit:
	@command -v cargo-deny >/dev/null || (echo "Install cargo-deny first: cargo install --locked cargo-deny" && false)
	cargo deny --all-features check
	@if [ -f packages/native/Cargo.toml ]; then \
		cargo deny --all-features --manifest-path packages/native/Cargo.toml check; \
	fi
	pnpm audit --prod

build:
	cargo build --release -p milestones-api -p milestones-database
	$(MAKE) --no-print-directory wasm
	pnpm --filter @milestones/web build

clean:
	docker compose down -v
	cargo clean
	find . -name node_modules -type d -prune -exec rm -rf {} +
	find . \( -name dist -o -name out -o -name .run \) -type d -prune -exec rm -rf {} +

# Desktop and mobile apps (optional).
-include native.mk
