//! Milestones for iOS (`apps/ipa/README.md`): asks for a server, then shows its Web UI in a Tauri 2
//! web view, with the shared commands and setup from `packages/native`.

mod hosted;

use milestones_native::commands;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    milestones_native::logging();
    let result = tauri::Builder::default()
        // The navigation rules in `hosted.rs` decide which links leave the app.
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            hosted::open(app.handle())?;
            milestones_native::show(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            hosted::server,
            hosted::connect
        ])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        tracing::error!(error = %error, "native.app.failed");
        std::process::exit(1);
    }
}
