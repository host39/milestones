# The Tauri apps (`apps/dap`, `apps/apk`, `apps/ios`) and `packages/native` are their own
# Cargo workspace (`packages/native/README.md`): the root targets never build them, since they need
# WebKitGTK, the Android NDK, or Xcode. `scripts/create-project.mjs --no-native` removes this file.

.PHONY: desktop apk native-check dev-desktop desktop-window

NATIVE := packages/native
NATIVE_CHECK_PACKAGES := -p milestones-native -p milestones-dap -p milestones-apk

desktop:
	pnpm --filter @milestones/web build
	pnpm --filter @milestones/dap tauri build

# `tauri android init` writes the Android Studio project to `apps/apk/gen/android` the first time;
# apps/apk/stage.mjs adds the reader to its Java source set before each Tauri build.
apk:
	pnpm --filter @milestones/web build
	test -d apps/apk/gen/android || pnpm --filter @milestones/apk tauri android init --ci
	pnpm --filter @milestones/apk tauri android build --debug --apk --target aarch64

native-check:
	mkdir -p apps/web/dist
	cargo fmt --manifest-path $(NATIVE)/Cargo.toml $(NATIVE_CHECK_PACKAGES) -- --check
	cargo clippy --manifest-path $(NATIVE)/Cargo.toml $(NATIVE_CHECK_PACKAGES) --all-targets -- -D warnings
	cargo test --manifest-path $(NATIVE)/Cargo.toml $(NATIVE_CHECK_PACKAGES)

dev-desktop:
	$(MAKE) --no-print-directory -j 2 dev-web desktop-window

desktop-window:
	pnpm --filter @milestones/dap tauri dev
