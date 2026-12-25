#[path = "src/selection.rs"]
mod selection;

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tools: Vec<_> = milestones_tools::catalog()
        .iter()
        .filter(|tool| selection::published(tool))
        .map(milestones_tools::Tool::definition)
        .collect();
    let output = PathBuf::from(std::env::var("OUT_DIR")?).join("tools.json");
    std::fs::write(output, serde_json::to_string(&tools)?)?;
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/selection.rs");
    Ok(())
}
