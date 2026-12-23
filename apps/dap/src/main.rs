//! Milestones for Linux, Windows, and macOS (`apps/dap/README.md`): the web app in a Tauri 2
//! window, with the shared commands and setup from `packages/native`.

// Hides the extra console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod hosted;
#[cfg(target_os = "linux")]
mod server;

use milestones_native::commands;
#[cfg(target_os = "linux")]
use tauri::Manager;

fn main() {
    milestones_native::logging();
    let result = tauri::Builder::default()
        // A second launch shows the running window instead of starting the app twice.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            milestones_native::show(app);
        }))
        .setup(|app| {
            #[cfg(target_os = "linux")]
            open(app)?;
            #[cfg(not(target_os = "linux"))]
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?.build()?;
            milestones_native::show(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![commands::app_info])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        tracing::error!(error = %error, "native.app.failed");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn open(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let config = &app.config().app.windows[0];
    match server::read(&app.path().app_config_dir()?)? {
        Some(server) => hosted::open(app.handle(), config, server)?,
        None => {
            tauri::WebviewWindowBuilder::from_config(app, config)?.build()?;
        }
    }
    Ok(())
}
