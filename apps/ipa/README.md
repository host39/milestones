# Milestones: iOS

The Tauri 2 app for iPhone and iPad. It asks for your server and then shows that server's Web UI, so it has every feature of the browser, encrypted accounts included. Shared commands and setup come from [packages/native](../../packages/native/README.md).

| Part | Where |
| --- | --- |
| Entry point | `src/lib.rs`: the `#[tauri::mobile_entry_point]`, plugins, and the commands |
| Window | `src/hosted.rs`: connects to the server, keeps the window on it, opens other links in Safari and saves downloads |
| Connect page | `apps/web/src/ios/connect.tsx`, the only page the app brings along |
| Configuration | `tauri.conf.json` (identifier `app.milestones`), additions to `Info.plist` in `Info.ios.plist`, permissions in `capabilities/`, icons in `icons/ios` |

## Install

[AltStore Classic](https://faq.altstore.io/altstore-classic/your-altstore) installs the app and signs it with your own Apple Account. There is no App Store or TestFlight build.

1. Set up AltStore Classic on the iPhone, with AltServer on a computer.
2. Get the `.ipa` from the [releases](https://github.com/host39/milestones/releases) (`milestones-<version>-ios-unsigned.ipa`), or unzip the `ios` artifact of a [Desktop and mobile apps](https://github.com/host39/milestones/actions/workflows/native.yml) run.
3. In AltStore, open My Apps, tap + and choose the file.

With a free Apple Account, three such apps can be active at once, AltStore included, and each stops opening after 7 days. AltStore refreshes them while the iPhone can reach AltServer. To upgrade, install the newer `.ipa` over the app: the server and the session stay. Deleting the app deletes them.

## Use

Enter the HTTPS address where the Web UI is deployed. The iPhone must trust its certificate. If the server is at home, iOS asks for access to the local network, and the app cannot reach the server without it.

You stay signed in after closing the app. **Change Server** is on the sign-in page, so sign out first. Downloads are in the Files app, under On My iPhone, Milestones.

What iOS does not let the app do:

- Security keys and passkeys need an entitlement from Apple. Verify with an authenticator or recovery code, and unlock an encrypted account with its password, passphrase or recovery key.
- Printing a Roadmap. Download the PNG instead.
- Sign-in with a provider that refuses web views inside apps, such as Google.

## Build

`make ipa` builds the unsigned `gen/apple/build/arm64/Milestones.ipa`. It needs a Mac with Xcode, and no Apple developer account. The first run writes the Xcode project to `gen/apple`, which is not committed. `pnpm --filter @milestones/ipa tauri ios dev` runs the app in the simulator.

The `ios` job of the **Desktop and mobile apps** workflow does the same, then starts the app in an iPhone simulator and checks that it asks for a server (`scripts/ios-smoke.sh`). It runs only while the Actions variable `IOS_BUILDS` is `true`.

The app has not been tried on a real iPhone.
