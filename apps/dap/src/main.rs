//! Milestones for Linux, Windows, and macOS (`apps/dap/README.md`): the web app in a Tauri 2
//! window, with the shared commands and setup from `packages/native`.

// Hides the extra console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod server;

use milestones_native::commands;
#[cfg(target_os = "linux")]
use tauri::{
    Manager, WebviewUrl, WebviewWindowBuilder,
    menu::{MenuBuilder, MenuItemBuilder},
    webview::NewWindowResponse,
};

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
    let mut config = app.config().app.windows[0].clone();
    let server = server::read(&app.path().app_config_dir()?)?;
    let origin = server.as_ref().map(tauri::Url::origin);
    if let Some(server) = server {
        config.url = WebviewUrl::External(server);
    }
    let mut window = WebviewWindowBuilder::from_config(app, &config)?;

    if let Some(origin) = origin {
        let reload = MenuItemBuilder::with_id("reload", "Reload")
            .accelerator("Ctrl+R")
            .build(app)?;
        let menu = MenuBuilder::new(app).item(&reload).build()?;
        window = window
            .on_navigation(move |next| next.origin() == origin)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .menu(menu)
            .on_menu_event(|window, event| {
                if event.id().as_ref() == "reload"
                    && let Some(webview) = window
                        .app_handle()
                        .get_webview_window(milestones_native::MAIN)
                    && let Err(error) = webview.reload()
                {
                    tracing::warn!(error = %error, "native.window.reload.failed");
                }
            });
    }

    window.build()?;
    Ok(())
}
