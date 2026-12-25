//! The HTTP server: the axum app on hyper's HTTP/1 connections, with the limits `axum::serve`
//! leaves out. Without a timer, hyper never closes a client that sends its request headers slowly
//! or not at all, and nothing caps the number of open connections.
//!
//! The deadline for a whole request (handler and body) is the `deadline` middleware.

mod addresses;
#[cfg(test)]
mod limits;
mod progress;

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use axum::response::IntoResponse;
use hyper::body::Incoming;
use hyper::server::conn::http1::Builder;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use rsauth::IpRange;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tower::ServiceExt;

use crate::helpers::serve::addresses::{Addresses, Lease};
use crate::helpers::serve::progress::{Activity, Socket};

/// Connection limits of [`serve`].
#[derive(Clone, Debug)]
pub struct Limits {
    /// Time a client has to send a request's headers, on a new connection and between requests
    /// on a kept-alive one.
    pub header_read: Duration,
    /// Open connections at once. Accepting waits while the server is full.
    pub connections: usize,
    /// Time without a body frame or a successful response write.
    pub idle: Duration,
    /// Connection budget for one resolved address.
    pub per_address: usize,
    /// The same proxy boundary that RSAuth uses for sign-in.
    pub trusted_proxies: Arc<[IpRange]>,
    /// Time open requests have to finish once the server is asked to stop.
    pub shutdown: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            header_read: Duration::from_secs(10),
            connections: 1024,
            idle: Duration::from_secs(30),
            per_address: 64,
            trusted_proxies: Arc::default(),
            // Below the 10 seconds `docker stop` waits before it kills the process.
            shutdown: Duration::from_secs(8),
        }
    }
}

/// Serves `app` on `listener` until `shutdown` resolves, then gives open requests
/// [`Limits::shutdown`] to finish and drops the rest, so a stream or a slow client cannot keep
/// the process alive.
///
/// Each request carries its peer as `ConnectInfo<SocketAddr>`, which rsauth's limits per address
/// read.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    limits: Limits,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let mut builder = Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(limits.header_read);
    let slots = Arc::new(Semaphore::new(limits.connections));
    let addresses = Addresses::new(
        limits.trusted_proxies,
        limits.per_address.min(limits.connections / 2).max(1),
    );
    let graceful = GracefulShutdown::new();
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);

    loop {
        let slot = tokio::select! {
            slot = Arc::clone(&slots).acquire_owned() => slot.map_err(io::Error::other)?,
            () = &mut shutdown => break,
        };
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(error) => {
                    // Usually out of file descriptors: wait instead of spinning on the error.
                    tracing::warn!(error = %error, "api.server.accept.failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            },
            () = &mut shutdown => break,
        };
        let Some(lease) = addresses.accept(peer.ip()) else {
            // Do not queue excess sockets behind other clients.
            continue;
        };
        let connection = connection(
            stream,
            peer,
            app.clone(),
            lease,
            &builder,
            &graceful,
            limits.idle,
        );
        // The set keeps finished tasks until they are joined.
        while connections.try_join_next().is_some() {}
        connections.spawn(async move {
            connection.await;
            drop(slot);
        });
    }

    drop(listener);
    if tokio::time::timeout(limits.shutdown, graceful.shutdown())
        .await
        .is_err()
    {
        tracing::warn!("api.server.shutdown.requests-dropped");
        connections.shutdown().await;
    }
    Ok(())
}

fn connection<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: T,
    peer: SocketAddr,
    router: Router,
    lease: Lease,
    builder: &Builder,
    graceful: &GracefulShutdown,
    idle: Duration,
) -> impl Future<Output = ()> + Send + use<T> {
    let activity = Activity::default();
    let requests = activity.clone();
    let service = service_fn(move |request: Request<Incoming>| {
        let router = router.clone();
        let requests = requests.clone();
        let admitted = lease.admit(request.headers());
        async move {
            if !admitted {
                return Ok((
                    StatusCode::TOO_MANY_REQUESTS,
                    [(header::CONNECTION, "close")],
                )
                    .into_response());
            }
            let mut request = request.map(|body| requests.receive(body));
            // Authentication needs the actual peer for its own trust decision.
            request
                .extensions_mut()
                .insert(ConnectInfo::<SocketAddr>(peer));
            let response = router.oneshot(request).await;
            requests.progress();
            response
        }
    });
    let socket = Socket {
        io: stream,
        activity: activity.clone(),
    };
    let connection = graceful.watch(builder.serve_connection(TokioIo::new(socket), service));
    async move {
        tokio::select! {
            biased;
            result = connection => {
                if let Err(error) = result {
                    tracing::debug!(error = %error, "api.server.connection.closed");
                }
            }
            () = activity.idle(idle) => {
                tracing::debug!("api.server.connection.idle");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::oneshot;

    use super::*;

    async fn start(limits: Limits) -> (SocketAddr, oneshot::Sender<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let app = Router::new().route(
            "/",
            get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }),
        );
        let (stop, stopped) = oneshot::channel();
        tokio::spawn(serve(listener, app, limits, async {
            let _ = stopped.await;
        }));
        (address, stop)
    }

    async fn get_root(address: SocketAddr) -> String {
        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
            .await
            .expect("write");
        let mut response = String::new();
        stream.read_to_string(&mut response).await.expect("read");
        response
    }

    #[tokio::test]
    async fn answers_requests_with_their_peer_known() {
        let (address, _stop) = start(Limits::default()).await;
        let response = get_root(address).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("127.0.0.1"), "{response}");
    }

    #[tokio::test]
    async fn closes_a_connection_whose_headers_never_finish() {
        let limits = Limits {
            header_read: Duration::from_millis(200),
            ..Limits::default()
        };
        let (address, _stop) = start(limits).await;
        let mut slow = TcpStream::connect(address).await.expect("connect");
        slow.write_all(b"GET / HTTP/1.1\r\nHost: te")
            .await
            .expect("write");

        let mut rest = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(5), slow.read_to_end(&mut rest)).await;
        assert!(read.is_ok(), "the server kept the slow connection open");
        assert!(get_root(address).await.starts_with("HTTP/1.1 200"));
    }

    #[tokio::test]
    async fn stops_while_a_request_never_finishes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let (entered, running) = oneshot::channel();
        let entered = Arc::new(std::sync::Mutex::new(Some(entered)));
        let app = Router::new().route(
            "/",
            get(move || async move {
                if let Some(entered) = entered.lock().expect("lock").take() {
                    let _ = entered.send(());
                }
                std::future::pending::<()>().await;
            }),
        );
        let (stop, stopped) = oneshot::channel::<()>();
        let limits = Limits {
            shutdown: Duration::from_millis(200),
            ..Limits::default()
        };
        let server = tokio::spawn(serve(listener, app, limits, async {
            let _ = stopped.await;
        }));

        let request = tokio::spawn(get_root(address));
        running.await.expect("the request reached its handler");
        stop.send(()).expect("server is running");

        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("the server kept waiting for the request")
            .expect("task")
            .expect("served");
        assert_eq!(request.await.expect("task"), "");
    }

    #[tokio::test]
    async fn waits_for_a_free_slot_when_full() {
        let limits = Limits {
            connections: 1,
            ..Limits::default()
        };
        let (address, _stop) = start(limits).await;
        let held = TcpStream::connect(address).await.expect("connect");
        // Give the server time to accept the held connection and take the only slot.
        tokio::time::sleep(Duration::from_millis(100)).await;

        let waiting = tokio::spawn(get_root(address));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !waiting.is_finished(),
            "a second connection was served while full"
        );

        drop(held);
        let response = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("served once the slot is free")
            .expect("task");
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }
}
