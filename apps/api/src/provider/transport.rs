//! One direct HTTP/1 request per operation. No proxy, redirects, retries or shared cookies.
//! Poll the connection in the request future so cancellation drops the socket.
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes, to_bytes};
use axum::http::{Request, Response, StatusCode};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::ServerName};
use url::{Host, Url};

use crate::config::private_address;
use crate::provider::Failure;

const MAX_BODY: usize = 512 * 1024;

pub(super) async fn get(url: &Url, request: Request<Body>) -> Result<Bytes, Failure> {
    send(url, request, buffer).await
}

pub(super) async fn buffer(response: Response<Incoming>) -> Result<Bytes, Failure> {
    to_bytes(Body::new(response.into_body()), MAX_BODY)
        .await
        .map_err(|_| Failure::Endpoint)
}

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
