use async_trait::async_trait;
use copilot_plugin::{HttpRequest, fetch, now, random, write};
use jiff::Timestamp;
use milestones_client::{Call, Fault, Payload, Reply, Seen, Server};
use serde_json::Value;
use zeroize::Zeroizing;

const AGENT: &str = concat!("Milestones in Copilot/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Origin(pub String);

impl Origin {
    pub fn parse(address: &str) -> Result<Self, String> {
        let invalid = || "Enter an HTTPS Milestones server address without a path.".to_owned();
        let uri: http::Uri = address.trim().parse().map_err(|_| invalid())?;
        let authority = uri.authority().ok_or_else(invalid)?;
        if uri.scheme_str() != Some("https")
            || authority.as_str().contains('@')
            || uri.path() != "/"
            || uri.query().is_some()
        {
            return Err(invalid());
        }
        let host = uri.host().ok_or_else(invalid)?.to_ascii_lowercase();
        let port = uri.port_u16().filter(|port| *port != 443);
        Ok(Self(match port {
            Some(port) => format!("https://{host}:{port}"),
            None => format!("https://{host}"),
        }))
    }

    pub async fn send(
        &self,
        call: Call,
        token: Option<&str>,
        owner: Option<uuid::Uuid>,
    ) -> Option<Reply> {
        if !call.path.starts_with("/api/") || call.path.starts_with("//") {
            return None;
        }
        let url = format!("{}{}", self.0, call.path);
        let authorization = token.map(|token| Zeroizing::new(format!("Bearer {token}")));
        let owner = owner.map(|owner| owner.to_string());
        let mut headers: Vec<_> = call
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        headers.extend([("accept", "application/json"), ("x-client-name", AGENT)]);
        if let Some(authorization) = &authorization {
            headers.push(("authorization", authorization.as_str()));
        }
        if let Some(owner) = &owner {
            headers.push(("x-milestones-owner", owner.as_str()));
        }
        let body = match &call.payload {
            Payload::Empty => None,
            Payload::Json(body) => {
                headers.push(("content-type", "application/json"));
                Some(body.as_bytes())
            }
            Payload::Bytes(body) => {
                headers.push(("content-type", "application/octet-stream"));
                Some(body.as_slice())
            }
        };
        let response = fetch(HttpRequest {
            method: &call.method,
            url: &url,
            headers: &headers,
            body,
        })
        .await
        .ok()?;
        Some(Reply {
            status: response.status,
            headers: Vec::new(),
            body: response.body,
        })
    }

    /// Requests used for sign-in and to read the vault header before trying an entered secret.
    pub async fn json(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        token: Option<&str>,
    ) -> Result<Value, String> {
        let call = Call {
            method: method.to_owned(),
            path: path.to_owned(),
            headers: Vec::new(),
            payload: body.map_or(Payload::Empty, |body| Payload::Json(body.to_string())),
        };
        let reply = self
            .send(call, token, None)
            .await
            .ok_or("Milestones could not be reached.")?;
        if reply.status == 202 {
            return Err(
                "This sign-in needs another step. Use the Milestones app to open your data."
                    .to_owned(),
            );
        }
        if !reply.is_success() {
            let problem = match reply.code() {
                Some("ACCOUNT_LOCKED") => {
                    "Sign in on a known device, reset your password, or ask your administrator."
                }
                _ if reply.status == 401 => "Sign in to Milestones again in Copilot's settings.",
                _ => "Milestones refused the request. Check the account in Milestones.",
            };
            return Err(problem.to_owned());
        }
        if reply.status == 204 {
            return Ok(Value::Null);
        }
        let mut value: Value = serde_json::from_slice(&reply.body)
            .map_err(|_| "Milestones returned an invalid answer.")?;
        value
            .get_mut("data")
            .map(Value::take)
            .ok_or("Milestones returned an invalid answer.".to_owned())
    }
}

pub struct Host {
    pub origin: Origin,
    pub token: Zeroizing<String>,
    pub account: uuid::Uuid,
    pub memory_key: String,
}

#[async_trait(?Send)]
impl Server for Host {
    async fn send(&self, call: Call) -> Option<Reply> {
        self.origin
            .send(call, Some(&self.token), Some(self.account))
            .await
    }

    async fn remember(&self, seen: &Seen) -> Result<(), Fault> {
        let seen = serde_json::to_string(seen)?;
        write(&self.memory_key, Some(&seen))
            .await
            .map_err(|_| Fault::Offline)
    }
}

pub fn time() -> Timestamp {
    let millis = i64::try_from(now()).expect("the host's clock fits in a timestamp");
    Timestamp::from_millisecond(millis).expect("the host provides a valid clock")
}

fn fill(bytes: &mut [u8]) {
    for chunk in bytes.chunks_mut(32) {
        chunk.copy_from_slice(&random::<32>()[..chunk.len()]);
    }
}

fn legacy(bytes: &mut [u8]) -> Result<(), getrandom_legacy::Error> {
    fill(bytes);
    Ok(())
}

getrandom_legacy::register_custom_getrandom!(legacy);

/// getrandom 0.4 uses this symbol for its custom backend. The allocation may be uninitialized.
#[unsafe(no_mangle)]
unsafe fn __getrandom_v03_custom(output: *mut u8, size: usize) -> Result<(), getrandom::Error> {
    let mut offset = 0;
    while offset < size {
        let amount = (size - offset).min(32);
        let chunk = random::<32>();
        // SAFETY: getrandom gives us a writable allocation of size bytes, and the host
        // initializes every byte of the separate stack array before returning it.
        unsafe { std::ptr::copy_nonoverlapping(chunk.as_ptr(), output.add(offset), amount) };
        offset += amount;
    }
    Ok(())
}
