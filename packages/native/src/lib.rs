//! Shared Rust for the Milestones Tauri apps (`packages/native/README.md`): the commands every
//! shell registers and the setup every shell runs (logging, the main window). Platform code stays
//! in its app (`apps/dap`, `apps/apk`, `apps/ios`); this package never depends on an app.

pub mod commands;

use tauri::{AppHandle, Manager, Runtime};
use tracing_subscriber::EnvFilter;

/// The label of the app's only window (`tauri.conf.json`).
pub const MAIN: &str = "main";

/// Logs to stderr, filtered by `RUST_LOG` (default `info`).
pub fn logging() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
}

/// Shows the main window; desktop shells also unminimize and focus it.
pub fn show<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN) {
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
