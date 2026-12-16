//! Commands the web app invokes in every shell (`invoke("app_info")` from `@tauri-apps/api`).
//! Add shared commands here and register them in each app's `generate_handler!`.

use serde::Serialize;
use tauri::{AppHandle, PackageInfo, Runtime};

/// What the web app can show about the native app.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub platform: &'static str,
}

/// The app's version and the platform it runs on.
fn info(package: &PackageInfo) -> AppInfo {
    AppInfo {
        version: package.version.to_string(),
        platform: std::env::consts::OS,
    }
}

#[tauri::command]
pub fn app_info<R: Runtime>(app: AppHandle<R>) -> AppInfo {
    info(app.package_info())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_version_and_platform() {
        let package = PackageInfo {
            name: "Milestones".to_owned(),
            version: "1.2.3".parse().unwrap(),
            authors: "",
            description: "",
            crate_name: "milestones",
        };
        let info = info(&package);
        assert_eq!(info.version, "1.2.3");
        assert_eq!(info.platform, std::env::consts::OS);
    }
}
