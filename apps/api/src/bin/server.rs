//! Long-running HTTP server (the default entrypoint).

#[path = "server/web.rs"]
mod web;

use std::net::SocketAddr;
use std::process::ExitCode;

use milestones_api::helpers::bootstrap::{ApiContext, Runtime};
use milestones_core::BoxError;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> ExitCode {
    let context = match ApiContext::create(Runtime::Server).await {
        Ok(context) => context,
        Err(error) => {
            // The logger may not be installed yet, so this is the one place that writes to stderr.
            #[expect(
                clippy::print_stderr,
                reason = "the logger is not installed yet, so stderr is the only output"
            )]
            {
                eprintln!("api.server.start.failed {error}");
            }
            return ExitCode::FAILURE;
        }
    };

    match serve(context).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %error, "api.server.failed");
            ExitCode::FAILURE
        }
    }
}

async fn serve(context: ApiContext) -> Result<(), BoxError> {
    let host = context.config.host.clone();
    let port = context.config.port;
    let app = match std::env::var_os("WEB_ROOT") {
        Some(root) => crate::web::mount(context.app.clone(), root.into()).await?,
        None => context.app.clone(),
    };
    let listener = TcpListener::bind((host.as_str(), port)).await?;
    tracing::info!(
        host,
        port,
        environment = %context.config.environment,
        "api.server.listening"
    );

    let collector = context.collect_attachments();
    let jobs = context.start_jobs();
    let stream_shutdown = context.stream_shutdown.clone();
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown().await;
        if let Some(stop) = stream_shutdown {
            stop.send_replace(true);
        }
    })
    .await;

    if let Some(collector) = collector {
        collector.abort();
        let _ = collector.await;
    }
    if let Some(jobs) = jobs {
        jobs.stop().await;
    }
    context.close().await;
    result?;
    tracing::info!("api.server.stopped");
    Ok(())
}

/// Resolves on Ctrl+C or SIGTERM so in-flight requests can finish.
async fn shutdown() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(error = %error, "api.server.signal.unavailable");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = interrupt => tracing::info!(signal = "SIGINT", "api.server.shutdown"),
        () = terminate => tracing::info!(signal = "SIGTERM", "api.server.shutdown"),
    }
}
