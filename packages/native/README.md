# Milestones: Native

Shared Rust for the Tauri 2 apps: `apps/dap` (Linux, Windows, macOS), `apps/apk` (Android), and `apps/ipa`. Each app is a thin shell that adds its platform's plugins and calls in here.

| Part | Where |
| --- | --- |
| Commands | `src/commands.rs`: commands the web app invokes in every shell (`app_info` as an example); register each in every app's `generate_handler!` |
| App setup | `src/lib.rs`: logging and showing the main window |
| Connected server | `src/server.rs` keeps its address, `src/navigation.rs` keeps the window on it (Linux and iOS) |

Put code every shell needs here (a local store, sync, shared commands) and platform code in its app (a tray in `apps/dap`, widgets in `apps/apk`). This package never depends on an app (`pnpm boundaries`).

## Cargo Workspace

`Cargo.toml` here is also the workspace root of the Tauri apps (excluded from the repository's root workspace), because the Tauri crates need WebKitGTK, the Android NDK, or Xcode, which the API and the web build do not. One `Cargo.lock` and one `target/` folder serve every shell, so the `tauri` version, its plugins, and the identifier stay in step. `make native-check` checks the whole workspace; the root `make check` does not build it.

The Tauri CLI finds `tauri.conf.json` in the folder it runs from before it looks in `./src-tauri`, so each app keeps its configuration at its folder root.
