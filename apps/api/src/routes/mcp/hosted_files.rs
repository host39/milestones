//! Runs the connector's file operations on the same short-lived account engine.

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_client::Engine;
use milestones_core::{Attachment, DomainError, DomainResult, WorkScope};
use milestones_tools::{Files, NewFile};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::hosted::Transport;

pub(super) enum Job {
    Read(Attachment, oneshot::Sender<DomainResult<Vec<u8>>>),
    Add(
        WorkScope,
        NewFile,
        oneshot::Sender<DomainResult<Attachment>>,
    ),
}

pub(super) struct FilesOf(pub mpsc::Sender<Job>);

impl FilesOf {
    async fn ask<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<DomainResult<T>>) -> Job,
    ) -> DomainResult<T> {
        let closed = || DomainError::internal("api.mcp.files.closed", "The tool request ended.");
        let (send, receive) = oneshot::channel();
        self.0.send(make(send)).await.map_err(|_| closed())?;
        receive.await.map_err(|_| closed())?
    }
}

#[async_trait]
impl Files for FilesOf {
    async fn read(&self, attachment: &Attachment) -> DomainResult<Vec<u8>> {
        self.ask(|send| Job::Read(attachment.clone(), send)).await
    }

    async fn add(
        &self,
        _: Uuid,
        scope: WorkScope,
        file: NewFile,
        _: Timestamp,
    ) -> DomainResult<Attachment> {
        self.ask(|send| Job::Add(scope, file, send)).await
    }
}

pub(super) async fn serve<T>(
    engine: &Engine<Transport>,
    mut jobs: mpsc::Receiver<Job>,
    answer: impl Future<Output = T>,
) -> T {
    tokio::pin!(answer);
    loop {
        tokio::select! {
            done = &mut answer => return done,
            Some(job) = jobs.recv() => match job {
                Job::Read(attachment, send) => {
                    let _ = send.send(result(engine.read_attachment(&attachment).await).await);
                }
                Job::Add(scope, file, send) => {
                    let added = engine.attach_to_task(scope, &file.name, &file.media_type, &file.bytes).await;
                    let _ = send.send(result(added).await);
                }
            }
        }
    }
}

async fn result<T>(result: Result<T, milestones_client::Fault>) -> DomainResult<T> {
    match result {
        Ok(result) => Ok(result),
        Err(fault) => {
            let (code, message) = fault.explain().await;
            Err(DomainError::business_rule(message, code))
        }
    }
}
