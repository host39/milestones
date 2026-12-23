use std::process::ExitCode;

use milestones_mcp::commands::{Commands, Console, Terminal, USAGE};
use milestones_mcp::{Error, Result};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();
    match run(std::env::args().skip(1).collect()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            Console.say(&error.to_string());
            ExitCode::FAILURE
        }
    }
}

async fn run(mut arguments: Vec<String>) -> Result<()> {
    let mut profile = "default".to_owned();
    if let Some(at) = arguments.iter().position(|word| word == "--profile") {
        if at + 1 == arguments.len() {
            return Err(Error::Refused("--profile needs a name.".to_owned()));
        }
        profile = arguments.remove(at + 1);
        arguments.remove(at);
    }
    if arguments == ["--version"] {
        Console.say(concat!("milestones-mcp ", env!("CARGO_PKG_VERSION")));
        return Ok(());
    }
    if arguments.is_empty() || arguments.iter().any(|word| word == "--help") {
        Console.say(USAGE);
        return Ok(());
    }
    let command = arguments.remove(0);
    Commands::new(profile)?.run(&command, &arguments).await
}
