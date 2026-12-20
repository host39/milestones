.PHONY: help install update update-latest api-env setup dev dev-api dev-web dev-web-https run-api run-web-api migrate seed migrations contracts test test-db test-bruno lint format type-check boundaries check ci build clean

.DEFAULT_GOAL := help

API_ENV := apps/api/.env.local
WITH_API_ENV := bash scripts/with-env.sh $(API_ENV)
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
	@echo "  test           Rust and TypeScript unit tests"
	@echo "  test-db        Tests that need Postgres (ignored by default)"
	@echo "  test-bruno     Bruno API tests (starts the API if needed)"
	@echo "  lint           rustfmt, clippy, Rust import paths, Biome, markdownlint"
	@echo "  format         Auto-fix formatting and lint"
	@echo "  type-check     cargo check + tsc across the workspace"
	@echo "  boundaries     Enforce crate dependency rules"
	@echo "  check          format + lint + type-check + test + boundaries"
	@echo "  ci             check without writes, plus contract drift"
	@echo "  build          Release API binaries + production web bundle"
	@if [ -f native.mk ]; then \
		echo "  desktop        Build the Linux desktop app (.deb, AppImage) into packages/native/target"; \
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

setup: install api-env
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

test:
	cargo test --workspace
	pnpm test

test-db:
	$(WITH_API_ENV) cargo test --workspace -- --ignored

test-bruno:
	bash scripts/test-bruno.sh

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets --all-features -- -D warnings
	bash scripts/lint-rust-imports.sh
	pnpm check:egress
	pnpm check:all
	pnpm check:markdown

format:
	cargo fmt --all
	pnpm check:fix:all
	pnpm check:markdown:fix

type-check:
	cargo check --workspace --all-targets --all-features
	pnpm type-check

boundaries:
	pnpm boundaries

.PHONY: audit
audit:
	cargo deny --all-features check
	cargo deny --all-features --manifest-path packages/native/Cargo.toml check
	pnpm audit --prod

check: format lint type-check test boundaries

ci: lint type-check test boundaries contracts
	git diff --exit-code -- $(CONTRACTS_TS) || (echo "Run 'make contracts' and commit the result." && false)
	@test -z "$$(git ls-files --others --exclude-standard -- $(CONTRACTS_TS))" || (echo "Untracked bindings: run 'make contracts' and commit." && false)

build:
	cargo build --release -p milestones-api -p milestones-database
	pnpm --filter @milestones/web build

clean:
	docker compose down -v
	cargo clean
	find . -name node_modules -type d -prune -exec rm -rf {} +
	find . \( -name dist -o -name out -o -name .run \) -type d -prune -exec rm -rf {} +

# Desktop and mobile apps (optional).
-include native.mk
