# Platform Scope

Apply this rule when selecting or implementing platform work. Use the owner's scope, dependencies and live issues to decide which platforms apply. Default to backend first, web including any requested PWA next, then Android, then desktop with Linux first. macOS and Windows come last and wait until the owner approves them. Skip absent or deferred platforms. A template, existing shell or generic reference to mobile support does not authorize another client.

## No iOS

The supported platforms are the web, Android, Linux, macOS and Windows. There are no iPhone or iPad apps, and none are planned. Apple makes it too hard to install an app without a paid developer account. It allows three sideloaded apps at a time, each signed again every 7 days, which most people would not manage.

- Never add an iOS shell, build job, release artifact, native code or documentation claim. Delete any that a template or tool generates.
- Never open an issue for iOS work. When an issue covers iOS and other platforms, plan only the others.
- A web app may still work in an iPhone browser. That needs no iOS project.

## Windows and macOS CI

Windows and macOS apps stay supported, but their CI is paused until shortly before a release, because those runners are slow and scarce. Android and Linux CI always runs. Two GitHub repository variables turn the rest on. Each one is off unless its value is `true`.

| Variable | Turns on |
| --- | --- |
| `ENABLE_EXE` | The Windows runners, builds and release files |
| `ENABLE_DMG` | The macOS runners, builds and release files, for both Apple silicon and Intel |

- Build and check a repository's first Windows or macOS app on its own runners as usual. Once that is merged, put every runner, build and release file of that platform behind its variable. Do not comment the jobs out or delete them.
- Gate all of them, also on pushes to the default branch, manual runs and tags. A skipped job must not hold back what depends on it. A release without them publishes the other files and does not promise the missing ones.
- Keep the apps working while a variable is off. A change that touches shared or platform code updates the Windows and macOS side in the same pull request. Check it from Linux where the crates allow it, such as Clippy with `--target x86_64-pc-windows-gnu` or `--target aarch64-apple-darwin`, and say in the pull request what did not run.
- Keep the code, build targets, packaging and scripts for Intel Macs (`x86_64-apple-darwin`). Do not delete them as unused.
- Say in the install guide that these packages follow with a later release.
- Only the owner turns them on.

## App Distribution

Build requested apps and tools with GitHub Actions and publish their artifacts through GitHub releases. Do not plan or implement app-signing, notarization, or publication to official or third-party app stores unless the owner changes this direction. Preserve unrelated security controls. If a platform cannot build, install, or update under this constraint, report the specific limitation; do not silently introduce a signing or store workflow.
