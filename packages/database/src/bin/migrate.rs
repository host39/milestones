//! Applies migrations, then creates or updates the `readonly` role and its grants.
//!
//! `make migrate` runs this with `apps/api/.env.local` loaded.

use std::process::ExitCode;

use milestones_database::operations::migrate;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    migrate::execute().await
}
