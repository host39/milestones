//! Exercise the real HTTP/1 driver on bounded in-memory sockets. Paused time
//! avoids keeping real connections open or sleeping through large transfers.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode, header};
use axum::routing::{get, post};
use futures_util::stream;
use hyper::server::conn::http1::Builder;
use hyper_util::rt::TokioTimer;
use hyper_util::server::graceful::GracefulShutdown;
use milestones_middleware::REQUEST_TIMEOUT;
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::testing::Fakes;
use rsauth::{AuthConfig, EncryptionConfig, RsAuth};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};
use tokio::task::JoinHandle;
use tokio::time::{Instant, advance, timeout};

use crate::helpers::serve::addresses::Addresses;
use crate::helpers::serve::{Limits, connection};
use crate::helpers::testing::{config, send};
use crate::{AppDependencies, create_app};

const FIRST: &str = "192.0.2.1:1234";
const OTHER: &str = "198.51.100.3:1234";
const SITE: &str = "https://planner.example.com";
const MIB: usize = 1024 * 1024;
const JSON: &str = "application/json";
const FORM: &str = "application/x-www-form-urlencoded";
const AUTH: [(&str, &str); 5] = [
    ("/oauth/register", JSON),
    ("/oauth/token", FORM),
    ("/oauth/authorize", FORM),
    ("/api/auth/opaque/login/start", JSON),
    ("/web/api/auth/opaque/login/start", JSON),
];

fn open(
    addresses: &Arc<Addresses>,
    graceful: &GracefulShutdown,
    app: &Router,
    peer: &str,
) -> Option<(DuplexStream, JoinHandle<()>)> {
    let peer = peer.parse::<SocketAddr>().unwrap();
    let lease = addresses.accept(peer.ip())?;
    let (client, socket) = duplex(64 * 1024);
    let mut builder = Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(Limits::default().header_read);
    let server = connection(
        socket,
        peer,
        app.clone(),
        lease,
        &builder,
        graceful,
        Limits::default().idle,
    );
    Some((client, tokio::spawn(server)))
}

async fn oauth() -> Router {
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().unwrap());
    let key = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .opaque_setup(Fakes::SETUP)
        .setup_token("test-only-setup-token")
        .encryption(EncryptionConfig::new(key.expose()).unwrap())
        .access_tokens(true)
        .build()
        .unwrap();
    let auth = RsAuth::builder()
        .ports(Fakes::new().ports())
        .config(config)
        .build()
        .await
        .unwrap();
    create_app(AppDependencies {
        db: milestones_database::create_pool(&settings.db),
        config: settings,
        stream_shutdown: Default::default(),
        auth,
        attachments: None,
    })
}

fn open_to_limit(
    app: &Router,
    addresses: &Arc<Addresses>,
    graceful: &GracefulShutdown,
) -> Vec<(DuplexStream, JoinHandle<()>)> {
    let limits = Limits::default();
    let held: Vec<_> = (0..limits.connections)
        .filter_map(|_| open(addresses, graceful, app, FIRST))
        .collect();
    assert_eq!(held.len(), limits.per_address);
    held
}

async fn assert_health(app: &Router, addresses: &Arc<Addresses>, graceful: &GracefulShutdown) {
    let (mut client, task) = open(addresses, graceful, app, OTHER).unwrap();
    let mut response = Vec::new();
    timeout(Duration::from_secs(2), async {
        client
            .write_all(b"GET /health HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        client.read_to_end(&mut response).await.unwrap();
        task.await.unwrap();
    })
    .await
    .unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200"));
}

async fn assert_capacity(app: &Router, route: &str, headers: &[u8], close_by: Duration) {
    let limits = Limits::default();
    let addresses = Addresses::new(Arc::default(), limits.per_address);
    let graceful = GracefulShutdown::new();
    let mut held = open_to_limit(app, &addresses, &graceful);
    for (socket, _) in &mut held {
        socket.write_all(headers).await.unwrap();
    }
    assert_health(app, &addresses, &graceful).await;
    assert!(held.iter().all(|(_, task)| !task.is_finished()), "{route}");
    timeout(close_by + Duration::from_secs(1), async {
        for (_, task) in held.iter_mut() {
            task.await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("idle connections did not close for {route}"));
}

#[tokio::test(start_paused = true)]
async fn unfinished_authentication_requests_have_the_ordinary_deadline() {
    let app = oauth().await;
    for (route, content_type) in AUTH {
        let body = Body::from_stream(stream::pending::<Result<Bytes, Infallible>>());
        let mut request = Request::post(route).header(header::CONTENT_TYPE, content_type);
        if route.starts_with("/web/") {
            request = request
                .header(header::ORIGIN, SITE)
                .header("X-Milestones-CSRF", "1");
        }
        let reply = timeout(
            REQUEST_TIMEOUT + Duration::from_secs(1),
            send(app.clone(), request.body(body).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(reply.status, StatusCode::REQUEST_TIMEOUT, "{route}");
    }
}

#[tokio::test(start_paused = true)]
async fn one_sender_cannot_block_health_for_another_address() {
    let app = oauth()
        .await
        .route("/slow-upload", post(|_: Bytes| async {}));
    let idle = Limits::default().idle;
    for (route, content_type) in AUTH {
        let browser = format!("Origin: {SITE}\r\nX-Milestones-CSRF: 1\r\n");
        let origin = if route.starts_with("/web/") {
            &browser
        } else {
            ""
        };
        let headers = format!(
            "POST {route} HTTP/1.1\r\nHost: test\r\n{origin}Content-Type: {content_type}\r\nContent-Length: 1\r\nConnection: close\r\n\r\n"
        );
        // A 408 is a successful socket write and starts a fresh idle window.
        assert_capacity(&app, route, headers.as_bytes(), REQUEST_TIMEOUT + idle).await;
    }
    assert_capacity(
        &app,
        "streamed upload",
        b"POST /slow-upload HTTP/1.1\r\nHost: test\r\nContent-Length: 1\r\nConnection: close\r\n\r\n",
        idle,
    )
    .await;
    assert_capacity(
        &app,
        "static asset headers",
        b"GET /static/js/index.abcd012345.js HTTP/1.1\r\nHost: test",
        Limits::default().header_read,
    )
    .await;
}

fn download() -> Router {
    Router::new().route(
        "/backup",
        get(|| async {
            const CHUNK: usize = 64 * 1024;
            let blocks = (0..500 * MIB / CHUNK)
                .map(|_| Ok::<_, Infallible>(Bytes::from_static(&[5; CHUNK])));
            (
                [(header::CONTENT_LENGTH, (500 * MIB).to_string())],
                Body::from_stream(stream::iter(blocks)),
            )
        }),
    )
}

async fn request_backup(mut socket: DuplexStream) -> BufReader<DuplexStream> {
    socket
        .write_all(b"GET /backup HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = BufReader::new(socket);
    let mut line = String::new();
    response.read_line(&mut line).await.unwrap();
    assert!(line.starts_with("HTTP/1.1 200"), "{line}");
    loop {
        line.clear();
        assert!(response.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            return response;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_steady_500_mib_download_finishes_while_an_unread_download_closes() {
    let limits = Limits::default();
    let addresses = Addresses::new(Arc::default(), limits.per_address);
    let graceful = GracefulShutdown::new();
    let app = oauth().await.merge(download());
    let held = open_to_limit(&app, &addresses, &graceful);
    let mut silent = Vec::new();
    let began = Instant::now();
    for (socket, task) in held {
        silent.push((request_backup(socket).await, task));
    }
    assert_health(&app, &addresses, &graceful).await;
    assert!(silent.iter().all(|(_, task)| !task.is_finished()));

    let (steady_socket, steady_task) = open(&addresses, &graceful, &app, OTHER).unwrap();
    let mut response = timeout(Duration::from_secs(2), request_backup(steady_socket))
        .await
        .unwrap();
    let released = async {
        timeout(limits.idle + Duration::from_secs(1), async {
            for (_, task) in &mut silent {
                task.await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(began.elapsed() >= limits.idle);
        assert!(!steady_task.is_finished());
        assert!(
            addresses
                .accept(FIRST.parse::<SocketAddr>().unwrap().ip())
                .is_some()
        );
    };
    let steady = async {
        let mut block = vec![0; MIB];
        for _ in 0..500 {
            response.read_exact(&mut block).await.unwrap();
            assert_eq!((block[0], block[MIB - 1]), (5, 5));
            advance(Duration::from_secs(10)).await;
        }
        assert_eq!(response.read(&mut block).await.unwrap(), 0);
    };
    tokio::join!(released, steady);
    drop(silent);
    steady_task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_idle_clock_stops_when_the_server_is_processing_a_received_upload() {
    let addresses = Addresses::new(Arc::default(), 1);
    let graceful = GracefulShutdown::new();
    let app = Router::new().route(
        "/upload",
        post(|bytes: Bytes| async move {
            assert_eq!(&bytes[..], b"abcde");
            tokio::time::sleep(Duration::from_secs(90)).await;
            "saved"
        }),
    );
    let (mut client, task) = open(&addresses, &graceful, &app, FIRST).unwrap();
    client.write_all(b"POST /upload HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 5\r\n\r\n").await.unwrap();
    for byte in b"abcde" {
        client.write_all(&[*byte]).await.unwrap();
        tokio::task::yield_now().await;
        advance(Duration::from_secs(10)).await;
    }
    let mut response = String::new();
    client.read_to_string(&mut response).await.unwrap();
    assert!(response.ends_with("saved"), "{response}");
    task.await.unwrap();
}
