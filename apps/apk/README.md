# Milestones: Android

The Tauri 2 app for Android: the `apps/web` build in a system web view, with the shared commands and setup from [packages/native](../../packages/native/README.md).

| Part | Where |
| --- | --- |
| Entry point | `src/lib.rs`: the `#[tauri::mobile_entry_point]`, plugins, and the commands |
| Encrypted accounts | `src/engine.rs` runs `packages/client`. `Encryption.java` and `Engine.java` in `src/android` pass requests to it and keep its key ([ADR-006](../../docs/adr/006-end-to-end-encryption.md)) |
| Configuration | `tauri.conf.json` (identifier, Content Security Policy), permissions in `capabilities/`, icons in `icons/android` |
| Android project | `gen/android`: written by `tauri android init` on the first `make apk`; commit it once you change it (permissions, Kotlin plugins, signing) |

## Build the Debug APK

From the repository root, install the [workspace prerequisites](../../README.md#prerequisites) and the [Android prerequisites for Tauri 2](https://v2.tauri.app/start/prerequisites/#android), including Java 21 and the Android SDK and NDK. Set `NDK_HOME` to the installed NDK and add the Rust Android target.

```bash
rustup target add aarch64-linux-android
make install
make apk
```

The debug APK for arm64 devices is under `apps/apk/gen/android/app/build/outputs/apk/`. [Native CI](https://github.com/host39/milestones/actions/workflows/native.yml) also uploads it as the `android` artifact when Android build inputs change.

## Run on Android

1. Use a test server the phone or emulator can reach over HTTPS through a certificate Android trusts. To set one up, follow the [PostgreSQL and HTTPS deployment steps](../../docs/deployment-container.md#run). Use that server’s browser UI to create the first administrator if needed.
2. Install the debug APK on an arm64 phone or emulator. With a connected device, run `adb install <path-to-debug.apk>`.
3. Open Milestones, enter the server’s HTTPS origin, and sign in. Tap **New** to create a goal. Open the goal and tap **New** to create a project, then open the project and tap **New** to add a task.
4. Sign in to the same server with the same account in the browser, open the project, and confirm that the goal, project, and task are present.
5. For an [encrypted account](../../docs/encryption.md), turn encryption on in the browser, then sign in on the phone. Close and open the app: it stays unlocked. Turn off **Stay Unlocked on This Phone** in the settings, open the app again, and unlock it with the password, the passphrase and the recovery key.
