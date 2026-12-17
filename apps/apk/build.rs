fn main() {
    let reader = tauri_build::InlinedPlugin::new().commands(&[
        "connect", "restore", "start", "finish", "projects", "tasks", "task", "status", "logout",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().plugin("reader", reader))
        .expect("the Tauri build step failed");
}
