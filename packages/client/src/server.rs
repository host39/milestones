//! The way to the server, which the app brings.

use async_trait::async_trait;
use axum::response::Response;
use http_body_util::BodyExt;
use milestones_contracts::sealed::SealedRecordDto;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;

use crate::fault::Fault;

#[derive(Clone, Debug)]
pub enum Payload {
    Empty,
    /// A JSON text.
    Json(String),
    /// A file, as `application/octet-stream`.
    Bytes(Vec<u8>),
}

/// A request to the signed-in server, or one for [`crate::Engine::request`].
#[derive(Clone, Debug)]
pub struct Call {
    pub method: String,
    /// The path and the query.
    pub path: String,
    /// `If-Match` and the like. The transport adds sign-in and content type.
    pub headers: Vec<(String, String)>,
    pub payload: Payload,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

use crate::keys::Seen;

/// The signed-in server and this device's copy of what it has.
///
/// Futures stay on one thread, because a browser has only one for them.
#[async_trait(?Send)]
pub trait Server {
    /// Hosted jobs only work on their account's records. Device sharing upkeep stays disabled.
    fn hosted(&self) -> bool {
        false
    }

    /// `None` when there was no answer.
    async fn send(&self, call: Call) -> Option<Reply>;

    /// Save this account's non-secret memory before any encrypted writes. Persistent devices
    /// must store it outside session and account-cache storage. Ephemeral callers have no store.
    async fn remember(&self, _seen: &Seen) -> Result<(), Fault> {
        Ok(())
    }

    /// The latest locally saved device observation, which another tab may have extended.
    async fn remembered(&self) -> Option<Seen> {
        None
    }

    /// Once per engine, before the first read. The identity is not a secret. It survives key
    /// replacement and changes when the account starts over.
    fn bind_cache(&self, _identity: &str) {}

    /// The sealed records of a space that this device kept, in the order of their positions.
    async fn kept(&self, _space: Uuid) -> Vec<SealedRecordDto> {
        Vec::new()
    }

    /// Returns true when the durable copy at `after` was extended. Zero starts a new copy.
    async fn keep(&self, _space: Uuid, _after: i64, _records: &[SealedRecordDto]) -> bool {
        false
    }

    /// The preceding durable record checkpoint, if a cache write displaced it.
    async fn kept_checkpoint(
        &self,
        _space: Uuid,
        _history: Uuid,
        _seq: i64,
    ) -> Vec<SealedRecordDto> {
        Vec::new()
    }

    /// Preserves a locally reviewed copy before changing the active cache.
    async fn keep_checkpoint(
        &self,
        space: Uuid,
        after: i64,
        records: &[SealedRecordDto],
        _checkpoint: Option<(Uuid, i64)>,
    ) -> bool {
        self.keep(space, after, records).await
    }

    /// Forgets a space.
    async fn drop_kept(&self, _space: Uuid) {}

    /// Atomically forget all reviewed copies only while every complete copy still matches.
    /// A client without atomic compare-and-delete must leave the copies alone.
    async fn forget_reviewed(&self, _expected: &[(Uuid, Vec<SealedRecordDto>)]) -> bool {
        false
    }
}

impl Reply {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The code of an error answer.
    pub fn code(&self) -> Option<&str> {
        #[derive(serde::Deserialize)]
        struct Code<'a> {
            code: &'a str,
        }
        serde_json::from_slice::<Code<'_>>(&self.body)
            .ok()
            .map(|body| body.code)
    }

    pub(crate) async fn read(response: Response) -> Self {
        let (parts, body) = response.into_parts();
        Self {
            status: parts.status.as_u16(),
            headers: parts
                .headers
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_owned()))
                })
                .collect(),
            // The shared routes answer from memory.
            body: body
                .collect()
                .await
                .map(|body| body.to_bytes().to_vec())
                .unwrap_or_default(),
        }
    }
}

/// The answers of both servers put a single value in `data`.
#[derive(serde::Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(serde::Deserialize)]
struct Items<T> {
    items: Vec<T>,
}

/// Typed requests.
pub(crate) struct Api<'a, S>(pub &'a S);

impl<S: Server> Api<'_, S> {
    async fn call(&self, method: &str, path: String, payload: Payload) -> Result<Reply, Fault> {
        let call = Call {
            method: method.to_owned(),
            path,
            headers: Vec::new(),
            payload,
        };
        let reply = self.0.send(call).await.ok_or(Fault::Offline)?;
        if reply.is_success() {
            Ok(reply)
        } else {
            Err(Fault::Refused(reply))
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: impl Into<String>) -> Result<T, Fault> {
        let reply = self.call("GET", path.into(), Payload::Empty).await?;
        Ok(serde_json::from_slice::<Data<T>>(&reply.body)?.data)
    }

    pub async fn list<T: DeserializeOwned>(&self, path: String) -> Result<Vec<T>, Fault> {
        Self::items(self.call("GET", path, Payload::Empty).await?)
    }

    pub async fn post_list<T: DeserializeOwned>(
        &self,
        path: String,
        body: &impl Serialize,
    ) -> Result<Vec<T>, Fault> {
        Self::items(self.send("POST", path, body).await?)
    }

    fn items<T: DeserializeOwned>(reply: Reply) -> Result<Vec<T>, Fault> {
        Ok(serde_json::from_slice::<Items<T>>(&reply.body)?.items)
    }

    /// Like [`Api::get`], and `None` when it does not exist.
    pub async fn find<T: DeserializeOwned>(&self, path: String) -> Result<Option<T>, Fault> {
        match self.get(path).await {
            Ok(found) => Ok(Some(found)),
            Err(fault) if fault.is_missing() => Ok(None),
            Err(fault) => Err(fault),
        }
    }

    pub async fn send(
        &self,
        method: &str,
        path: impl Into<String>,
        body: &impl Serialize,
    ) -> Result<Reply, Fault> {
        let body = serde_json::to_string(body)?;
        self.call(method, path.into(), Payload::Json(body)).await
    }

    pub async fn act(&self, method: &str, path: impl Into<String>) -> Result<Reply, Fault> {
        self.call(method, path.into(), Payload::Empty).await
    }

    pub async fn upload(&self, path: String, bytes: Vec<u8>) -> Result<Uuid, Fault> {
        let reply = self.call("POST", path, Payload::Bytes(bytes)).await?;
        let body: Value = serde_json::from_slice(&reply.body)?;
        body["data"]["id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| Fault::Answer("the upload has no ID".to_owned()))
    }

    pub async fn download(&self, path: String) -> Result<Vec<u8>, Fault> {
        Ok(self.call("GET", path, Payload::Empty).await?.body)
    }
}
