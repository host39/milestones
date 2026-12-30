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

Administrators can choose **Settings → Manage Accounts in Browser**. Android opens the selected server in the system browser. Sign in there and open **Settings → Manage Accounts**. The browser uses its own session and prompts for your second factor when the server requires it.

## Verify on a Physical Android Phone

This checklist is for a manual run. The Android workflow builds the debug APK. Physical phone verification is still pending.

1. Follow the [deployment steps](../../docs/deployment-container.md#first-start) with disposable PostgreSQL and attachment volumes. Use a test server with an HTTPS certificate the phone trusts. Create the first administrator in the browser, then prepare a test account that signs in with a password.
2. Connect an arm64 phone and run `adb install -r <path-to-debug.apk>`. Open Milestones, enter the server’s HTTPS origin, and sign in to the test account. The default opens the account without an encryption prompt. Use **New** to create a goal, a project, and a task. Open the same account in the browser and confirm all three appear.
3. In the phone’s **Settings**, under **Who Can Open My Data**, choose **Only My Devices**. Save the recovery key outside the phone, set and confirm a separate passphrase, then choose **Allow Only My Devices**. Wait for key updates to complete. Unlock the same account in the browser with the passphrase and confirm both devices can still open the project and task.
4. On the phone, turn on **Stay Unlocked on This Phone**. Run `adb shell am force-stop app.milestones`, reopen Milestones, and check that the correct account opens. Turn **Stay Unlocked on This Phone** off, force-stop again, and confirm the phone asks you to unlock. Unlock with the recovery key and check that the same data opens.
5. In the browser’s **Settings → Encryption**, use **Add Password** if the private vault has no password unlock method. Change the password on the phone via **Settings → Change Password**. Check **Active Sessions** and confirm the previous browser session has ended. Sign in afresh in the browser with the new password and confirm it opens the same data. Change the password in the browser and repeat the check on the phone. Confirm the previous password can no longer sign in.
6. On the phone, choose **Allow the Server**, then confirm **Allow the Server to Open My Data**. Sign in afresh on both devices and confirm the goal, project, and task open without a separate vault prompt. See [Encryption](../../docs/encryption.md) for both access settings.
7. Attach a small test file, then use **Settings → Download Backup** to save a password-protected archive through Android’s file picker. In a separate disposable account, open **Settings → Import Backup**, select **Encrypted Backup (.zip.age)**, enter the backup password, and choose the file. Check the preview and complete the import. Open the imported goal, project, and task and compare the attachment with the original.
8. Sign in on the phone as the administrator and choose **Settings → Manage Accounts in Browser**. Check that the selected HTTPS server opens in the system browser and uses its own sign-in. In web Settings, approve a disposable account, disable it, and re-enable it. Check that the phone does not show the button when signed in as a regular account.

For a server using OpenID Connect, sign in on the phone as one disposable provider account and create a private project. Sign out, choose **Add Another Account**, enter a name for the second account on this phone, and sign in to a second disposable account. Verify that only the second account’s projects are shown. Sign out and select the first account again. Verify that choosing the second identity on the provider’s page is refused and that choosing the first identity opens its original project.
