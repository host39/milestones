//! The engine of an unlocked encrypted account (`packages/client`) for the Java side of the app
//! (`src/android/Engine.java`). It asks Java for the next request, so nothing here waits for a
//! command that the web view could send.

use std::cell::{Cell, Ref, RefCell};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::rc::Rc;

use async_trait::async_trait;
use milestones_client::{Bridge, Call, Fault, Folder, Memory, Payload, Reply, Seen, Server};
use milestones_contracts::sealed::SealedRecordDto;
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::Runtime;
use tauri::async_runtime::block_on;
use tauri::plugin::PluginHandle;
use tauri::plugin::mobile::PluginInvokeError;
use uuid::Uuid;

/// The way to the server through Java, which has the session, and the records on this phone.
struct Phone<R: Runtime> {
    java: PluginHandle<R>,
    account: Uuid,
    base: PathBuf,
    place: String,
    folder: RefCell<Folder>,
    shared_folder: RefCell<Folder>,
    scratch: PathBuf,
    /// A record was not kept, so nothing newer may be kept after it.
    broken: Cell<bool>,
}

impl<R: Runtime> Phone<R> {
    fn cache(&self, space: Uuid) -> Ref<'_, Folder> {
        if space == self.account {
            self.folder.borrow()
        } else {
            self.shared_folder.borrow()
        }
    }
}

#[derive(Deserialize)]
struct Answer {
    status: u16,
    body: String,
}

#[async_trait(?Send)]
impl<R: Runtime> Server for Phone<R> {
    async fn send(&self, call: Call) -> Option<Reply> {
        let download = call.method == "GET" && call.path.starts_with("/api/v1/sealed/files/");
        let mut file = None;
        let body = match call.payload {
            Payload::Empty => None,
            Payload::Json(body) => Some(body),
            Payload::Bytes(bytes) => {
                let mut upload = tempfile::tempfile_in(&self.scratch).ok()?;
                upload.write_all(&bytes).ok()?;
                file = Some(upload);
                None
            }
        };
        if download {
            file = Some(tempfile::tempfile_in(&self.scratch).ok()?);
        }
        let request = json!({
            "method": call.method,
            "path": call.path,
            "body": body,
            "file": file.as_ref().map(AsRawFd::as_raw_fd),
        });
        let answer: Result<Answer, _> = self
            .java
            .run_mobile_plugin_async("engineSend", request)
            .await;
        let answer = answer.ok()?;
        let body = if download && answer.status == 200 {
            let mut input = file?;
            input.rewind().ok()?;
            let mut bytes = Vec::new();
            input.read_to_end(&mut bytes).ok()?;
            bytes
        } else {
            answer.body.into_bytes()
        };
        Some(Reply {
            status: answer.status,
            headers: Vec::new(),
            body,
        })
    }

    async fn remember(&self, seen: &Seen) -> Result<(), Fault> {
        let saved: Result<Value, _> = self
            .java
            .run_mobile_plugin_async("engineRemember", json!({ "seen": seen }))
            .await;
        saved.map(drop).map_err(|_| Fault::Offline)
    }

    fn bind_cache(&self, identity: &str) {
        if identity
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            && !matches!(identity, "" | "." | "..")
        {
            let path = self.base.join(identity);
            *self.shared_folder.borrow_mut() = Folder::new(
                path.join("observations").join(&self.place),
                self.scratch.clone(),
            );
            *self.folder.borrow_mut() = Folder::new(path, self.scratch.clone());
        }
    }

    async fn kept(&self, space: Uuid) -> Vec<SealedRecordDto> {
        self.cache(space).kept(space)
    }

    async fn kept_checkpoint(&self, space: Uuid, history: Uuid, seq: i64) -> Vec<SealedRecordDto> {
        self.cache(space).kept_checkpoint(space, history, seq)
    }

    async fn keep(&self, space: Uuid, after: i64, records: &[SealedRecordDto]) -> bool {
        self.keep_checkpoint(space, after, records, None).await
    }

    async fn keep_checkpoint(
        &self,
        space: Uuid,
        after: i64,
        records: &[SealedRecordDto],
        checkpoint: Option<(Uuid, i64)>,
    ) -> bool {
        if self.broken.get() {
            return false;
        }
        if let Err(error) = self
            .cache(space)
            .keep_checkpoint(space, after, records, checkpoint)
        {
            if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidData | std::io::ErrorKind::NotFound
            ) {
                return false;
            }
            tracing::warn!(%error, "android.engine.keep.failed");
            self.broken.set(true);
            return false;
        }
        true
    }

    async fn drop_kept(&self, space: Uuid) {
        self.cache(space).drop_kept(space);
    }
}

fn work<R: Runtime>(java: &PluginHandle<R>) -> Result<(), PluginInvokeError> {
    #[derive(Deserialize)]
    struct Started {
        folder: PathBuf,
    }
    let Started { folder } = java.run_mobile_plugin("engineStart", ())?;
    let scratch = folder.parent().unwrap_or(&folder).to_owned();
    let phone = java.clone();
    let scope = Rc::new(RefCell::new((String::new(), String::new())));
    let selected = scope.clone();
    let mut bridge = Bridge::new(move |account| {
        let selected = selected.borrow();
        let owner = Memory::place(&selected.0, &account.id.to_string());
        let base = folder.join(&owner);
        let place = if selected.1.len() == 43
            && selected
                .1
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            selected.1.clone()
        } else {
            owner
        };
        Phone {
            java: phone.clone(),
            account: account.id,
            folder: RefCell::new(Folder::new(base.clone(), scratch.clone())),
            shared_folder: RefCell::new(Folder::new(
                base.join("observations").join(&place),
                scratch.clone(),
            )),
            base,
            place,
            scratch: scratch.clone(),
            broken: Cell::new(false),
        }
    });
    let mut answer = Value::Null;
    loop {
        let ask: Value = java.run_mobile_plugin("engineNext", json!({ "answer": answer }))?;
        if ask["name"] == "open" {
            let args = &ask["args"];
            *scope.borrow_mut() = (
                args["server"].as_str().unwrap_or_default().to_owned(),
                args["place"].as_str().unwrap_or_default().to_owned(),
            );
        }
        answer = block_on(bridge.answer(ask));
    }
}

/// Runs for as long as the app does. One request comes after the other.
pub fn start<R: Runtime>(java: PluginHandle<R>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("encryption".to_owned())
        .spawn(move || {
            if work(&java).is_err() {
                // The error can quote an answer, so it is not logged.
                tracing::error!("android.engine.stopped");
            }
        })?;
    Ok(())
}
