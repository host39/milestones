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
        "patch",
        "goal_details",
        "project_details",
        "create",
        "create_goal",
        "create_project",
        "tables",
        "table",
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
