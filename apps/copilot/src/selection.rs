use milestones_tools::{Access, Tool};

pub fn published(tool: &Tool) -> bool {
    tool.access == Access::Read && !matches!(tool.name, "read_attachment" | "list_taskies_links")
}
