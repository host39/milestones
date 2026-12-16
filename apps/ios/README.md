# Milestones: iOS

The Tauri 2 app for iOS: the `apps/web` build in a system web view, with the shared commands and setup from [packages/native](../../packages/native/README.md).

| Part | Where |
| --- | --- |
| Entry point | `src/lib.rs`: the `#[tauri::mobile_entry_point]`, plugins, and the commands |
| Configuration | `tauri.conf.json`, permissions in `capabilities/`, icons in `icons/ios` |

## Build

iOS needs a Mac with Xcode. From this folder, run `pnpm tauri ios init` once (it writes the Xcode project to `gen/apple`), then `pnpm tauri ios dev` or `pnpm tauri ios build` with your Apple team. CI only checks that the Rust code compiles for iOS, on the default branch.
