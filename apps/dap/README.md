# Milestones: Desktop

The Tauri 2 app for Linux, Windows, and macOS: the `apps/web` build in a system web view. Shared commands and setup come from [packages/native](../../packages/native/README.md).

| Part | Where |
| --- | --- |
| Entry point | `src/main.rs`: plugins (single instance), setup, and the commands |
| Configuration | `tauri.conf.json` (identifier, window, Content Security Policy), permissions in `capabilities/` |
| Icons | `icons/`, made from `icon.svg` with `pnpm tauri icon icon.svg` (move `icons/android` to `apps/apk/icons` and `icons/ios` to `apps/ios/icons`) |

## Linux Setup

Install the system libraries once (Debian and Ubuntu; see the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for other distributions):

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev file
```

| Command | Does |
| --- | --- |
| `make dev-desktop` | Runs the web dev server (:4000) and the app around it, with hot reload |
| `make native-check` | rustfmt, Clippy, and the tests of every Tauri app and `packages/native` |
| `make desktop` | Builds the `.deb` and the AppImage into `packages/native/target/release/bundle/` |

## Talking to the API

The web build calls `PUBLIC_API_URL` (`apps/web/.env.example`). Add that origin to `connect-src` in `tauri.conf.json`, and allow the app's origin in the API's `CORS_ALLOWED_ORIGINS` (`tauri.localhost`; [docs/env.md](../../docs/env.md)).

## Signing

The packages are not signed. Sign Windows and macOS builds with your own certificates before you ship them ([Tauri distribution guide](https://v2.tauri.app/distribute/)).
