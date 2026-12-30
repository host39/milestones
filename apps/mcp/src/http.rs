use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use http_body_util::{BodyExt, Full, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, USER_AGENT};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use milestones_client::{Call, Fault, Payload, Reply, Seen, Server};
use rustls::{ClientConfig, RootCertStore};
use serde_json::Value;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{Error, Location, Result};

const AGENT: &str = concat!("milestones-mcp/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const TIMEOUT: Duration = Duration::from_secs(120);
/// A page of sealed records, or a file.
const MAX_ANSWER: usize = 300 * 1024 * 1024;

/// The server that the person signed in to. It follows no redirects.
pub struct Http {
    base: Url,
    token: Option<Zeroizing<String>>,
    observation: Option<(Location, Mutex<Option<Seen>>)>,
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
}

impl Http {
    pub fn new(base: &str, token: Option<&str>) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| Error::refused(error.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut tcp = HttpConnector::new();
        tcp.enforce_http(false);
        tcp.set_connect_timeout(Some(CONNECT_TIMEOUT));
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .wrap_connector(tcp);
        Ok(Self {
            base: address(base)?,
            token: token.map(|token| Zeroizing::new(token.to_owned())),
            observation: None,
            client: Client::builder(TokioExecutor::new()).build(connector),
        })
    }

    #[must_use]
    pub fn with_token(self, token: &str) -> Self {
        Self {
            token: Some(Zeroizing::new(token.to_owned())),
            ..self
        }
    }

    pub fn base(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    /// What a sign-in is bound to.
    pub(crate) fn origin(&self) -> String {
        self.base.origin().ascii_serialization()
    }

    /// The JSON answer and its status. Fails for an error answer.
    pub(crate) async fn json(
        &self,
        method: &str,
        path: &str,
        body: &Value,
    ) -> Result<(u16, Value)> {
        let call = Call {
            method: method.to_owned(),
            path: path.to_owned(),
            headers: Vec::new(),
            payload: match body {
                Value::Null => Payload::Empty,
                body => Payload::Json(body.to_string()),
            },
        };
        let reply = self.send(call).await.ok_or(Error::Offline)?;
        let body: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
        if reply.is_success() {
            return Ok((reply.status, body));
        }
        if reply.status == 401 && self.token.is_some() {
            return Err(Error::Expired);
        }
        let message = body["error"].as_str().map(str::to_owned);
        let status = reply.status;
        Err(Error::Refused(message.unwrap_or_else(|| {
            format!("The server answered with status {status}.")
        })))
    }

    pub(crate) fn observing(mut self, location: Location) -> Result<(Self, Option<Seen>)> {
        let known = location.load_memory()?;
        self.observation = Some((location, Mutex::new(known.clone())));
        Ok((self, known))
    }

    async fn exchange(&self, call: Call) -> std::result::Result<Reply, String> {
        let url = self.base.join(call.path.trim_start_matches('/'));
        let url = url.map_err(|error| error.to_string())?;
        // A path must not lead to another server.
        if url.origin() != self.base.origin() {
            return Err("the path leaves the server".to_owned());
        }
        let mut request = Request::builder()
            .method(call.method.as_str())
            .uri(url.as_str())
            .header(USER_AGENT, AGENT)
            .header(ACCEPT, "application/json, text/event-stream");
        if let Some(token) = &self.token {
            let value = Zeroizing::new(format!("Bearer {}", token.as_str()));
            let mut value = HeaderValue::from_str(&value).map_err(|error| error.to_string())?;
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        for (name, value) in &call.headers {
            request = request.header(name, value);
        }
        let body = match call.payload {
            Payload::Empty => Bytes::new(),
            Payload::Json(body) => {
                request = request.header(CONTENT_TYPE, "application/json");
                Bytes::from(body)
            }
            Payload::Bytes(bytes) => {
                request = request.header(CONTENT_TYPE, "application/octet-stream");
                Bytes::from(bytes)
            }
        };
        let request = request
            .body(Full::new(body))
            .map_err(|error| error.to_string())?;
        let response = self.client.request(request).await;
        let (parts, body) = response.map_err(|error| error.to_string())?.into_parts();
        let body = Limited::new(body, MAX_ANSWER).collect().await;
        let headers = parts
            .headers
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())));
        Ok(Reply {
            status: parts.status.as_u16(),
            headers: headers.collect(),
            body: body.map_err(|error| error.to_string())?.to_bytes().to_vec(),
        })
    }
}

#[async_trait(?Send)]
impl Server for Http {
    async fn remember(&self, seen: &Seen) -> std::result::Result<(), Fault> {
        if let Some((location, before)) = &self.observation {
            let mut before = before.lock().expect("vault observation lock");
            location
                .remember(before.as_ref(), seen)
                .map_err(|error| Fault::Answer(error.to_string()))?;
            *before = Some(seen.clone());
        }
        Ok(())
    }

    async fn send(&self, call: Call) -> Option<Reply> {
        let answer = tokio::time::timeout(TIMEOUT, self.exchange(call)).await;
        match answer.unwrap_or_else(|_| Err("no answer in time".to_owned())) {
            Ok(reply) => Some(reply),
            Err(error) => {
                tracing::warn!(error, "mcp.server.unreachable");
                None
            }
        }
    }
}

/// HTTPS, or HTTP on this computer, so that no secret crosses a network in the clear.
fn address(base: &str) -> Result<Url> {
    let invalid = || {
        Error::refused(
            "The server address starts with https:// and has no username or password. http:// works for localhost only.",
        )
    };
    let mut url = Url::parse(base.trim()).map_err(|_| invalid())?;
    let is_local = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    let is_safe = url.scheme() == "https" || (url.scheme() == "http" && is_local);
    if !is_safe || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    url.set_query(None);
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_only_go_over_https_or_to_this_computer() {
        for (given, base) in [
            ("https://plan.example.com", "https://plan.example.com"),
            ("https://example.com/plan?a#b", "https://example.com/plan"),
            ("http://localhost:3000/", "http://localhost:3000"),
            ("http://[::1]:3000", "http://[::1]:3000"),
        ] {
            assert_eq!(Http::new(given, None).expect(given).base(), base);
        }
        for given in [
            "http://plan.example.com",
            "http://localhost.example.com",
            "https://localhost:secret@example.com",
            "plan.example.com",
            "file:///etc",
        ] {
            assert!(Http::new(given, None).is_err(), "{given}");
        }
    }
}
