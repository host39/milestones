//! An account for an app whose other parts cannot hold an [`Engine`]. Everything crosses as JSON.

use rsauth::vault::Header;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::engine::{Engine, Me};
use crate::fault::Fault;
use crate::keys::Seen;
use crate::server::{Call, Payload, Reply, Server};
use crate::vault::locked;
use crate::ways::Unlock;

#[cfg(target_os = "android")]
mod archive;

/// What the app asks for, as `{ "name": …, "args": … }`.
#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "args",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Ask {
    /// Opens an account silently or with an explicit unlock slot. Returns keys and memory.
    Open {
        account: Me,
        vault: Option<Box<Header>>,
        secret: Option<Unlock>,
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
    #[cfg(target_os = "android")]
    WriteBackup {
        owner: Uuid,
        file: i32,
        selection: milestones_contracts::ExportRequest,
        password: Option<String>,
    },
    #[cfg(target_os = "android")]
    PreviewBackup {
        owner: Uuid,
        file: i32,
        password: Option<String>,
    },
    #[cfg(target_os = "android")]
    RestoreBackup {
        owner: Uuid,
        file: i32,
        password: Option<String>,
        replacement: Option<String>,
        transfer: Option<String>,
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
                let keys = match secret {
                    Some(secret) => {
                        let vault = vault.ok_or_else(locked)?;
                        let epoch = seen.as_ref().and_then(|seen| seen.memory.seen());
                        Some(secret.open(&vault, epoch)?)
                    }
                    None => None,
                };
                let server = (self.connect)(&account);
                let engine = Engine::connect(server, account, keys, seen).await?;
                let exported = engine.keys().await.export();
                let seen = engine.seen().await;
                self.engine = Some(engine);
                Ok(json!({ "keys": exported, "seen": seen }))
            }
            Ask::Close => {
                self.engine = None;
                Ok(Value::Null)
            }
            Ask::Sync => {
                let engine = self.engine()?;
                engine.sync().await?;
                Ok(json!(engine.seen().await))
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
            #[cfg(target_os = "android")]
            Ask::WriteBackup {
                owner,
                file,
                selection,
                password,
            } => {
                let engine = self.backup_engine(owner)?;
                let output = archive::output(file)?;
                let archive = engine
                    .back_up(&archive::choice(selection)?, password)
                    .await?;
                archive::write(output, &archive)?;
                Ok(Value::Null)
            }
            #[cfg(target_os = "android")]
            Ask::PreviewBackup {
                owner,
                file,
                password,
            } => {
                let engine = self.backup_engine(owner)?;
                Ok(json!(
                    engine
                        .preview_backup(archive::read(file)?, password)
                        .await?
                ))
            }
            #[cfg(target_os = "android")]
            Ask::RestoreBackup {
                owner,
                file,
                password,
                replacement,
                transfer,
            } => {
                let engine = self.backup_engine(owner)?;
                let archive = archive::read(file)?;
                let preview = if let Some(token) = transfer {
                    engine.transfer_backup(archive, password, token).await?
                } else {
                    engine
                        .restore_backup(archive, password, replacement)
                        .await?
                };
                Ok(json!(preview))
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

    #[cfg(target_os = "android")]
    fn backup_engine(&self, owner: Uuid) -> Result<&Engine<S>, Fault> {
        let engine = self.engine()?;
        if engine.account() != owner {
            return Err(locked());
        }
        Ok(engine)
    }
}
