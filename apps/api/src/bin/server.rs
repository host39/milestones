//! Long-running HTTP server (the default entrypoint).

#[path = "server/setup.rs"]
mod setup;
#[path = "server/web.rs"]
mod web;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use milestones_api::helpers::bootstrap::ApiContext;
use milestones_api::helpers::serve::serve as serve_app;
use milestones_core::BoxError;
use milestones_database::operations::migrate;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<ExitCode, BoxError> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => Ok(run().await),
        (Some(command), None) if command == "migrate" => Ok(migrate::execute().await),
        (Some(command), None) if command == "setup" => {
            setup::generate(Path::new(".env"))?;
            Ok(ExitCode::SUCCESS)
        }
        (Some(command), None) if command == "healthcheck" => {
            healthcheck()?;
            Ok(ExitCode::SUCCESS)
        }
        (Some(command), None) if command == "reseal" => {
            milestones_api::helpers::bootstrap::reseal().await?;
            Ok(ExitCode::SUCCESS)
        }
        (Some(command), None) if command == "finish-restore" => {
            milestones_api::helpers::bootstrap::finish_restore().await?;
            Ok(ExitCode::SUCCESS)
        }
        _ => Err("usage: server [setup|migrate|reseal|finish-restore|healthcheck]".into()),
    }
}

fn healthcheck() -> Result<(), BoxError> {
    let port = std::env::var("PORT").map_or(Ok(3000), |value| value.parse::<u16>())?;
    let timeout = Duration::from_secs(2);
    let mut connection =
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), timeout)?;
    connection.set_read_timeout(Some(timeout))?;
    connection.set_write_timeout(Some(timeout))?;
    connection
        .write_all(b"GET /health/ready HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut status = [0; 13];
    connection.read_exact(&mut status)?;
    if status != *b"HTTP/1.1 200 " {
        return Err("server did not report readiness".into());
    }
    Ok(())
}

async fn run() -> ExitCode {
    let context = match ApiContext::create().await {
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
        Some(root) => {
            let habits = crate::web::Habits::from_env()?;
            crate::web::mount(
                context.app.clone(),
                root.into(),
                habits,
                context.oidc_issuer.as_deref(),
            )
            .await?
        }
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
    let result = serve_app(listener, app, context.connection_limits(), async move {
        shutdown().await;
        stream_shutdown.send_replace(true);
    })
    .await;

    if let Some(collector) = collector {
        collector.abort();
        let _ = collector.await;
    }
    jobs.stop().await;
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
