//! Commands the web app invokes in every shell (`invoke("app_info")` from `@tauri-apps/api`).
//! Add shared commands here and register them in each app's `generate_handler!`.

use serde::Serialize;

/// What the web app can show about the native app.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub platform: &'static str,
}

/// The app's version and the platform it runs on.
pub fn info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
    }
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    info()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_version_and_platform() {
        let info = info();
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.platform, std::env::consts::OS);
    }
}
