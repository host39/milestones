# Tauri

For desktop and Android shells with Tauri 2 around a web app. The language rules are in [Rust](RUST.md) and the screens follow [React](REACT.md). [Platform scope](../../ship-change/PLATFORMS.md) says which platforms exist.

## Commands

The shells usually have a Cargo workspace of their own.

| Step | Command |
| --- | --- |
| All checks on Linux | `make native-check`, where the repository has it |
| Format | `cargo fmt --all --check --manifest-path packages/native/Cargo.toml` |
| Lint | `cargo clippy --workspace --all-targets --manifest-path packages/native/Cargo.toml -- -D warnings` |
| Lint Android code | The same with `--target aarch64-linux-android`, because the host skips code behind `cfg(target_os = "android")` |
| Test | `cargo test --workspace --manifest-path packages/native/Cargo.toml` |

## Rules

| Rule | Fails when |
| --- | --- |
| **TAURI-01** A shell is thin. Code that two shells need lives in `packages/native`, and rules live in the domain. The app folder has no `src-tauri` folder. | The same command exists in two shells, or a command decides a business rule. |
| **TAURI-02** Each command is declared in `build.rs` with `AppManifest::commands`, registered in the handler and granted in a capability. A test compares the three lists. | `build.rs` only calls `tauri_build::build()`, which opens every command to every window. |
| **TAURI-03** Each window has its own capability with a description, its platforms and only the permissions it needs. | A capability names `*` as its window, or a small window can read the store. |
| **TAURI-04** The content security policy is strict in release and in development, without remote scripts. `wasm-unsafe-eval` is there only for WebAssembly. | `csp` is `null`, `devCsp` is set and weaker, or one of them allows a remote script. Without `devCsp`, development uses `csp`. |
| **TAURI-05** Commands that touch files, a database or the key store do not run on the main thread or block the async runtime. | A plain `fn` command does such work, or an `async` one makes a blocking call outside `spawn_blocking`. |
| **TAURI-06** Commands return typed errors that the web app can tell apart. | The error is a `String`. |
| **TAURI-07** Types that cross between Rust and the page are generated or tested with a shared case. | The page describes the type a second time by hand. |
| **TAURI-08** Large files cross as raw bytes, and a change sends only the changed records. | A command returns `Vec<u8>` as JSON, or sends the whole store. |
| **TAURI-09** Long-lived secrets stay in the key store of the system, and Android's backup leaves out the app's files. | A token lies in a plain file or in the page's storage. |
| **TAURI-10** Files, links and addresses from the page are checked again in Rust. | A command opens a path or a link that the page names without a check. |
