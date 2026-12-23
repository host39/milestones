# Milestones: Desktop

The Tauri 2 app for Linux, Windows, and macOS: the `apps/web` build in a system web view. Shared commands and setup come from [packages/native](../../packages/native/README.md).

| Part | Where |
| --- | --- |
| Entry point | `src/main.rs`: plugins (single instance), setup, and the commands |
| Connected server | `src/server.rs` reads its address, `src/hosted.rs` opens its windows |
| Configuration | `tauri.conf.json` (identifier, window, Content Security Policy), permissions in `capabilities/` |
| Package settings | `tauri.conf.json` for Linux, [`apps/exe`](../exe/tauri.conf.json) for the Windows installer and [`apps/dmg`](../dmg/tauri.conf.json) for the macOS disk image |
| Icons | `icons/`, made from `icon.svg` with `pnpm tauri icon icon.svg` (move `icons/android` to `apps/apk/icons`, and delete `icons/ios`) |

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
| `make exe` | On Windows, in Git Bash: builds the installer into `packages/native/target/release/bundle/nsis/` |
| `make dmg` | On a Mac: builds the disk image for its processor into `packages/native/target/release/bundle/dmg/` |

## Get the Packages

Run [**Desktop apps**](https://github.com/host39/milestones/actions/workflows/desktop.yml) from
GitHub Actions and download the `linux`, `windows` or `macos` artifact. Publishing a GitHub release
adds the same packages to it. They are not signed, so Windows and macOS warn before the first start.

The Windows and macOS jobs are switched off until shortly before the first release, so for now only
the Linux packages are built. The repository variable `WINDOWS_AND_MACOS` with the value `true` turns
them on. Until then, build those packages on such a computer with the commands above.

### Linux

Install the Debian package with `sudo apt install ./Milestones_*.deb` (Ubuntu 22.04 or newer). For
the AppImage, make the file executable and launch it. If FUSE is unavailable, launch it with
`APPIMAGE_EXTRACT_AND_RUN=1`.

### Windows

Open `Milestones_*-setup.exe`. When SmartScreen stops it, choose **More info**, then **Run anyway**.
It installs for your account only and needs no administrator. If WebView2 is missing, which is rare
on Windows 10 and 11, the installer downloads it from Microsoft.

### macOS

Needs a Mac with Apple silicon and macOS 13.3 or newer. Open `Milestones_*.dmg` and drag Milestones to
Applications. macOS blocks the first start: open **System Settings**, **Privacy & Security**, and
choose **Open Anyway**. From macOS 15 on, allow access to your local network if your server is on it.

The image for Intel Macs has a switch of its own. While the macOS jobs are on, the repository variable
`INTEL_MACS` with the value `true` builds and tests it too, as the artifact `macos-intel`.

### Upgrade

Install the newer package over the old one, with the app closed. Your server address and your
session stay.

## Connect to Your Server

Use the HTTPS origin where the Milestones Web UI is deployed. Save it in your per-user
configuration and relaunch Milestones.

Linux:

```sh
config="${XDG_CONFIG_HOME:-$HOME/.config}/app.milestones"
mkdir -p "$config"
printf '%s\n' 'https://milestones.example.com' > "$config/server"
```

Windows, in PowerShell:

```powershell
$config = "$env:APPDATA\app.milestones"
New-Item -ItemType Directory -Force $config | Out-Null
Set-Content -Encoding ascii "$config\server" 'https://milestones.example.com'
```

macOS:

```sh
config="$HOME/Library/Application Support/app.milestones"
mkdir -p "$config"
printf '%s\n' 'https://milestones.example.com' > "$config/server"
```

The address is an origin with an optional port. The app does not start with anything else in the
file. Without a saved address, Milestones opens
the bundled sample workspace. For a connected server, the app uses the hosted Web UI and its
same-origin RSAuth session. You stay signed in after closing the app. Changing the server requires
restarting the app. Use **Reload**
(Ctrl+R, or Command+R on a Mac) after a connection interruption. The computer must trust the
certificate of your server.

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
| Windows Server 2025 (CI) | Installer | The steps below, and uninstall |
| macOS 26 on Apple silicon (CI) | Disk image | The steps below |

`scripts/check-desktop-app.mjs` uses the installed app against a real server: start with the sample,
create the first account, a project and a task, upgrade from an older package, open again still
signed in, open a second window, save a file, sign out, and sign in again.

Wayland, Windows 10 and 11, security keys on Windows and macOS, and a complete sign-in
with a real provider are untested.
