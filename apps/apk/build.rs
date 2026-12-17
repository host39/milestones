fn main() {
    let reader = tauri_build::InlinedPlugin::new().commands(&[
        "connect",
        "restore",
        "start",
        "finish",
        "goals",
        "projects",
        "tasks",
        "task",
        "status",
        "create",
        "create_goal",
        "create_project",
        "boards",
        "board",
        "move",
        "roadmaps",
        "roadmap",
        "dates",
        "bind",
        "watch",
        "stop",
        "logout",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().plugin("reader", reader))
        .expect("the Tauri build step failed");
}
