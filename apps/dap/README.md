# Milestones: Desktop

The Tauri 2 app for Linux, Windows, and macOS: the `apps/web` build in a system web view. Shared commands and setup come from [packages/native](../../packages/native/README.md).

| Part | Where |
| --- | --- |
| Entry point | `src/main.rs`: plugins (single instance), setup, and the commands |
| Connected server | `src/server.rs` reads its address, `src/hosted.rs` opens its windows (Linux) |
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

## Install on Linux

Run **Desktop and mobile apps** from GitHub Actions with **linux** selected. The `linux`
artifact contains an Ubuntu 22.04-compatible `.deb` and AppImage. The job installs the Debian
package, checks its launcher entry and icons, and launches both formats on Ubuntu 22.04.

Install the Debian package with `sudo apt install ./Milestones_*.deb`. For the AppImage, make
the file executable and launch it. If FUSE is unavailable, launch it with
`APPIMAGE_EXTRACT_AND_RUN=1`.

## Connect to Your Server

Use the HTTPS origin where the Milestones Web UI is deployed. Save it in the desktop app's
per-user configuration and relaunch Milestones.

```sh
config="${XDG_CONFIG_HOME:-$HOME/.config}/app.milestones"
mkdir -p "$config"
printf '%s\n' 'https://milestones.example.com' > "$config/server"
```

The address is an origin with an optional port. Without a saved address, Milestones opens
the bundled sample workspace. For a connected server, the app uses the hosted Web UI and its
same-origin RSAuth session. You stay signed in after closing the app. Changing the server requires
restarting the app. Use **Reload**
(Ctrl+R) after a connection interruption. Upgrading the package leaves the per-user configuration
and webview profile in place.

The window stays on your server. It leaves only to sign in with your provider (OpenID Connect or a
reverse proxy such as Authelia) and until the provider returns. Links to other sites open in your browser,
and Milestones links that ask for a new tab open in a second window. Downloads go to your
downloads folder.

## Tested

| Distribution | Packages | What |
| --- | --- | --- |
| Ubuntu 22.04 (CI) | `.deb`, AppImage | Install, launcher entry, icons, visible window |
| Ubuntu 24.04 (X11) | `.deb`, AppImage | Password sign-in over HTTPS, restart, sign-out, starting without the server, reconnecting, second launch |
| Ubuntu 24.04 (X11) | `.deb` | Upgrade over an older package while signed in, search and forms by keyboard, Table, Board with drag and drop, Roadmap, task details, PNG download, print dialog, provider pages, outside links |

Wayland and a complete sign-in with a real provider are untested.

## Signing

The packages are not signed. Sign Windows and macOS builds with your own certificates before you ship them ([Tauri distribution guide](https://v2.tauri.app/distribute/)).
