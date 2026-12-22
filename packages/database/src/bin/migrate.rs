//! Local `make migrate` command.

use std::process::ExitCode;

use milestones_database::operations::migrate;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    migrate::execute().await
}
