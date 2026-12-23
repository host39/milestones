//! Milestones for Android (`apps/apk/README.md`): the web app in a Tauri 2 web view, with the shared
//! commands and setup from `packages/native`.

#[cfg(target_os = "android")]
mod engine;

use milestones_native::commands;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    milestones_native::logging();
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(
        tauri::plugin::Builder::<_, ()>::new("reader")
            .setup(|_app, api| {
                engine::start(api.register_android_plugin("app.milestones", "ReaderPlugin")?)?;
                Ok(())
            })
            .build(),
    );
    let result = builder
        .setup(|app| {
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
