//! The engine of an unlocked encrypted account (`packages/client`) for the Java side of the app
//! (`src/android/Engine.java`). It asks Java for the next request, so nothing here waits for a
//! command that the web view could send.

use std::cell::Cell;
use std::path::PathBuf;

use async_trait::async_trait;
use milestones_client::{Bridge, Call, Folder, Payload, Reply, Server};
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
    folder: Folder,
    /// A record was not kept, so nothing newer may be kept after it.
    broken: Cell<bool>,
}

#[derive(Deserialize)]
struct Answer {
    status: u16,
    body: String,
}

#[async_trait(?Send)]
impl<R: Runtime> Server for Phone<R> {
    async fn send(&self, call: Call) -> Option<Reply> {
        let body = match call.payload {
            Payload::Empty => None,
            Payload::Json(body) => Some(body),
            Payload::Bytes(_) => {
                tracing::error!("android.engine.file.unsupported");
                return None;
            }
        };
        let request = json!({ "method": call.method, "path": call.path, "body": body });
        let answer: Result<Answer, _> = self
            .java
            .run_mobile_plugin_async("engineSend", request)
            .await;
        answer.ok().map(|answer| Reply {
            status: answer.status,
            headers: Vec::new(),
            body: answer.body.into_bytes(),
        })
    }

    async fn kept(&self, space: Uuid) -> Vec<SealedRecordDto> {
        self.folder.kept(space)
    }

    async fn keep(&self, space: Uuid, records: &[SealedRecordDto]) {
        if self.broken.get() {
            return;
        }
        if let Err(error) = self.folder.keep(space, records) {
            tracing::warn!(%error, "android.engine.keep.failed");
            self.broken.set(true);
            self.folder.drop_kept(space);
        }
    }

    async fn drop_kept(&self, space: Uuid) {
        self.folder.drop_kept(space);
    }
}

fn work<R: Runtime>(java: &PluginHandle<R>) -> Result<(), PluginInvokeError> {
    #[derive(Deserialize)]
    struct Started {
        folder: PathBuf,
    }
    let Started { folder } = java.run_mobile_plugin("engineStart", ())?;
    let phone = java.clone();
    let mut bridge = Bridge::new(move |account| Phone {
        java: phone.clone(),
        folder: Folder::new(folder.join(account.id.to_string())),
        broken: Cell::new(false),
    });
    let mut answer = Value::Null;
    loop {
        let ask = java.run_mobile_plugin("engineNext", json!({ "answer": answer }))?;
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
