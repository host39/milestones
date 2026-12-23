//! An account for an app whose other parts cannot hold an [`Engine`]. Everything crosses as JSON.

use rsauth::vault::{Header, Keys};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::engine::{Engine, Me};
use crate::fault::Fault;
use crate::keys::Seen;
use crate::server::{Call, Payload, Reply, Server};
use crate::ways::Unlock;

/// What the app asks for, as `{ "name": …, "args": … }`.
#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "args",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Ask {
    /// Unlocks an account in place of the one before. Answers `keys` and `seen`, both for the next
    /// time, or `ACCOUNT_NOT_ENCRYPTED`.
    Open {
        account: Me,
        vault: Box<Header>,
        secret: Unlock,
        seen: Option<Seen>,
    },
    /// Forgets the keys and everything that was read.
    Close,
    /// Reads the changes of other devices. Answers `seen`.
    Sync,
    /// Answers a planning request with `status`, `headers` and `body`.
    Request {
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: Option<String>,
    },
    /// Answers the `path` and `body` of the request that asks the assistant.
    Chat {
        path: String,
        body: String,
    },
    Problems,
    KeyOf {
        account: Uuid,
    },
    /// Accepts the key of a person, and lets them into `target` if there is one.
    AcceptKey {
        account: Uuid,
        code: String,
        verified: bool,
        target: Option<Uuid>,
    },
}

/// At most one unlocked account.
pub struct Bridge<S> {
    connect: Box<dyn Fn(&Me) -> S>,
    engine: Option<Engine<S>>,
}

fn locked() -> Fault {
    Fault::rule("Your data is locked.", "ENCRYPTION_LOCKED")
}

fn write(reply: &Reply) -> Value {
    json!({
        "status": reply.status,
        "headers": reply.headers,
        "body": String::from_utf8_lossy(&reply.body),
    })
}

impl<S: Server> Bridge<S> {
    /// `connect` makes the way to the server for an account.
    pub fn new(connect: impl Fn(&Me) -> S + 'static) -> Self {
        Self {
            connect: Box::new(connect),
            engine: None,
        }
    }

    /// Answers `{ "value": … }`, or `{ "code": …, "message": … }`.
    pub async fn answer(&mut self, ask: Value) -> Value {
        // The error can quote a secret, so it is not passed on.
        let Ok(ask) = serde_json::from_value(ask) else {
            return json!({ "code": "INVALID", "message": "The request is invalid." });
        };
        match self.run(ask).await {
            Ok(value) => json!({ "value": value }),
            Err(fault) => {
                let (code, message) = fault.explain().await;
                json!({ "code": code, "message": message })
            }
        }
    }

    fn engine(&self) -> Result<&Engine<S>, Fault> {
        self.engine.as_ref().ok_or_else(locked)
    }

    async fn run(&mut self, ask: Ask) -> Result<Value, Fault> {
        match ask {
            Ask::Open {
                account,
                vault,
                secret,
                seen,
            } => {
                self.engine = None;
                let keys = secret.open(&vault, seen.as_ref().map(|seen| seen.epoch))?;
                self.open(account, keys, seen).await
            }
            Ask::Close => {
                self.engine = None;
                Ok(Value::Null)
            }
            Ask::Sync => {
                let engine = self.engine()?;
                engine.sync().await?;
                Ok(json!(engine.seen().await?))
            }
            Ask::Request {
                method,
                path,
                headers,
                body,
            } => {
                let call = Call {
                    method,
                    path,
                    headers,
                    payload: body.map_or(Payload::Empty, Payload::Json),
                };
                Ok(write(&self.engine()?.request(call).await))
            }
            Ask::Chat { path, body } => {
                let call = Call {
                    method: "POST".to_owned(),
                    path,
                    headers: Vec::new(),
                    payload: Payload::Json(body),
                };
                let call = self.engine()?.chat(&call).await.map_err(Fault::Refused)?;
                let Payload::Json(body) = call.payload else {
                    return Err(Fault::Answer("the chat has no body".to_owned()));
                };
                Ok(json!({ "path": call.path, "body": body }))
            }
            Ask::Problems => Ok(json!(self.engine()?.problems().await)),
            Ask::KeyOf { account } => Ok(json!(self.engine()?.key_of(account).await?)),
            Ask::AcceptKey {
                account,
                code,
                verified,
                target,
            } => {
                let engine = self.engine()?;
                match target {
                    Some(target) => engine.admit(target, account, &code, verified).await?,
                    None => engine.accept_key(account, &code, verified).await?,
                }
                Ok(Value::Null)
            }
        }
    }

    async fn open(&mut self, account: Me, keys: Keys, seen: Option<Seen>) -> Result<Value, Fault> {
        let exported = keys.export().to_string();
        let server = (self.connect)(&account);
        let engine = Engine::open(server, account, keys, seen).await?;
        // Without records in the server's sealed form, nothing may be written yet.
        if !engine.is_encrypted().await? {
            return Err(Fault::rule(
                "This account is not encrypted.",
                "ACCOUNT_NOT_ENCRYPTED",
            ));
        }
        let seen = engine.seen().await?;
        self.engine = Some(engine);
        Ok(json!({ "keys": exported, "seen": seen }))
    }
}
