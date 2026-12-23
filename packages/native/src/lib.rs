//! Shared Rust for the Milestones Tauri apps (`packages/native/README.md`): the commands every
//! shell registers, the setup every shell runs (logging, the main window), and the server that the
//! desktop and iOS apps open. Platform code stays in its app (`apps/dap`, `apps/apk`,
//! `apps/ipa`); this package never depends on an app.

pub mod commands;
pub mod navigation;
pub mod server;

use tauri::{AppHandle, Manager, Runtime};
use tracing_subscriber::EnvFilter;

/// The label of the app's first window (`tauri.conf.json`).
pub const MAIN: &str = "main";

/// Logs to stderr, filtered by `RUST_LOG` (default `info`).
pub fn logging() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
}

/// Shows the main window, or another one after it was closed; desktop shells also unminimize and
/// focus it.
pub fn show<R: Runtime>(app: &AppHandle<R>) {
    let mut windows = app.webview_windows();
    if let Some(window) = windows
        .remove(MAIN)
        .or_else(|| windows.into_values().next())
    {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let shown = window
            .show()
            .and_then(|()| window.unminimize())
            .and_then(|()| window.set_focus());
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let shown = window.show();
        if let Err(error) = shown {
            tracing::warn!(error = %error, "native.window.show.failed");
        }
    }
}
