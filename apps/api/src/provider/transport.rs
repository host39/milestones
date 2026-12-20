//! One direct HTTP/1 request per operation. No proxy, redirects, retries or shared cookies.
//! Poll the connection in the request future so cancellation drops the socket.
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, Response, StatusCode};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::ServerName};
use url::{Host, Url};

use crate::config::private_address;
use crate::provider::Failure;

pub(super) async fn send<T, F>(
    url: &Url,
    request: Request<Body>,
    read: impl FnOnce(Response<Incoming>) -> F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let port = url.port_or_known_default().ok_or(Failure::Denied)?;
    if url.scheme() == "http" {
        let ip = private_address(url).ok_or(Failure::Denied)?;
        let tcp = connect((ip, port)).await?;
        return exchange(tcp, request, read).await;
    }
    let (tcp, name) = match url.host().ok_or(Failure::Denied)? {
        Host::Domain(host) => {
            let name = ServerName::try_from(host.to_owned()).map_err(|_| Failure::Denied)?;
            // Resolve once and dial only approved addresses, retaining the
            // original authority for TLS verification and the Host header.
            let addresses = tokio::net::lookup_host((host, port))
                .await
                .map_err(|_| Failure::Endpoint)?
                .filter(|addr| public_address(addr.ip()))
                .collect::<Vec<_>>();
            if addresses.is_empty() {
                return Err(Failure::Denied);
            }
            (connect(addresses.as_slice()).await?, name)
        }
        Host::Ipv4(ip) => (connect((ip, port)).await?, ServerName::from(ip)),
        Host::Ipv6(ip) => (connect((ip, port)).await?, ServerName::from(ip)),
    };
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| Failure::Endpoint)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let stream = TlsConnector::from(Arc::new(tls))
        .connect(name, tcp)
        .await
        .map_err(|_| Failure::Endpoint)?;
    exchange(stream, request, read).await
}

// Private targets require an explicitly listed literal, never a DNS alias.
pub(super) fn public_address(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            (1..224).contains(&first)
                && !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!((first, second), (100, 64..=127) | (198, 18..=19))
        }
        IpAddr::V6(ip) => {
            (ip.segments()[0] & 0xe000) == 0x2000
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..]
                )
        }
    }
}

async fn connect(address: impl tokio::net::ToSocketAddrs) -> Result<TcpStream, Failure> {
    tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(address))
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| Failure::Endpoint)
}

pub(super) async fn exchange<T, F>(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    request: Request<Body>,
    read: impl FnOnce(Response<Incoming>) -> F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let (mut sender, connection) = http1::Builder::new()
        .max_headers(64)
        .max_header_size(32 * 1024)
        .max_buf_size(32 * 1024)
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|_| Failure::Endpoint)?;
    let response = async {
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| Failure::Endpoint)?;
        match response.status() {
            StatusCode::OK => read(response).await,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Failure::Key),
            StatusCode::NOT_FOUND => Err(Failure::Model),
            StatusCode::BAD_REQUEST => Err(classify_rejection(response.into_body()).await),
            _ => Err(Failure::Endpoint),
        }
    };
    tokio::pin!(response);
    tokio::select! {
        result = &mut response => result,
        done = connection => {
            done.map_err(|_| Failure::Endpoint)?;
            response.await
        }
    }
}

// Some OpenAI-compatible servers return 400 with a machine-readable error
// code. Only recognize fixed tokens, with a small limit on the upstream body.
async fn classify_rejection(body: Incoming) -> Failure {
    let Ok(bytes) = to_bytes(Body::new(body), 8192).await else {
        return Failure::Endpoint;
    };
    let Ok(error) = serde_json::from_slice::<Value>(&bytes) else {
        return Failure::Endpoint;
    };
    match error["error"]["code"].as_str() {
        Some("invalid_api_key") => Failure::Key,
        Some("model_not_found") => Failure::Model,
        _ => Failure::Endpoint,
    }
}
