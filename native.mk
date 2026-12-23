# The Tauri apps (`apps/dap`, `apps/apk`, `apps/ipa`) and `packages/native` are their own
# Cargo workspace (`packages/native/README.md`): the root targets never build them, since they need
# WebKitGTK, the Android NDK, or Xcode. `scripts/create-project.mjs --no-native` removes this file.

.PHONY: desktop apk ipa test-reader native-check dev-desktop desktop-window

JAVAC ?= javac
NATIVE := packages/native
NATIVE_CHECK_PACKAGES := -p milestones-native -p milestones-dap -p milestones-apk

desktop: wasm
	pnpm --filter @milestones/web build
	pnpm --filter @milestones/dap tauri build

# `tauri android init` writes the Android Studio project to `apps/apk/gen/android` the first time;
# apps/apk/stage.mjs adds the reader to its Java source set before each Tauri build.
apk: test-reader wasm
	pnpm --filter @milestones/web build
	test -d apps/apk/gen/android || pnpm --filter @milestones/apk tauri android init --ci
	pnpm --filter @milestones/apk tauri android build --debug --apk --target aarch64

# An unsigned .ipa: AltStore signs it with the Apple Account of whoever installs it. `tauri ios init`
# writes the Xcode project with Tauri's icon, so the app's icons go in after it.
ipa: wasm
	pnpm --filter @milestones/web build
	test -d apps/ipa/gen/apple || pnpm --filter @milestones/ipa tauri ios init --ci --skip-targets-install
	cp apps/ipa/icons/ios/*.png apps/ipa/gen/apple/Assets.xcassets/AppIcon.appiconset/
	pnpm --filter @milestones/ipa tauri ios build --no-sign --ci --target aarch64

# Exercise native HTTP, session and archive handling before the Android build.
test-reader:
	@set -eu; classes=$$(mktemp -d); trap 'rm -rf "$$classes"' EXIT; \
	$(JAVAC) -source 8 -target 8 -Xlint:-options -encoding UTF-8 -d "$$classes" \
		$(addprefix apps/apk/src/android/,Server.java Session.java Changes.java Backup.java Memory.java) \
		apps/apk/tests/ReaderTest.java; \
	java -ea -cp "$$classes" app.milestones.ReaderTest

native-check:
	mkdir -p apps/web/dist
	cargo fmt --manifest-path $(NATIVE)/Cargo.toml $(NATIVE_CHECK_PACKAGES) -- --check
	cargo clippy --manifest-path $(NATIVE)/Cargo.toml $(NATIVE_CHECK_PACKAGES) --all-targets -- -D warnings
	cargo test --manifest-path $(NATIVE)/Cargo.toml $(NATIVE_CHECK_PACKAGES)

dev-desktop: wasm
	$(MAKE) --no-print-directory -j 2 dev-web desktop-window

desktop-window:
	pnpm --filter @milestones/dap tauri dev
