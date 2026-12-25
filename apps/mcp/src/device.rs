use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_client::{Engine, Fault, Me, Seen, Server};
use milestones_core::domains::mcp::McpGrant;
use milestones_core::{Attachment, DomainError, DomainResult, WorkScope};
use milestones_tools::rpc::{Connection, Request, RpcError, respond};
use milestones_tools::{Access as Kind, ChangeLog, Files, NewFile, Services, Toolbox};
use rsauth::vault::Keys;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot};
use uuid::Uuid;

use crate::changes::Session;
use crate::{Access, Changes, Error, Result};

/// A file that a tool needs. Only the engine can reach the server, and it stays on its thread,
/// while the tools may run on any.
enum Job {
    Read(Attachment, oneshot::Sender<DomainResult<Vec<u8>>>),
    Add(
        WorkScope,
        NewFile,
        oneshot::Sender<DomainResult<Attachment>>,
    ),
}

struct Remote(mpsc::UnboundedSender<Job>);

impl Remote {
    async fn ask<T>(
        &self,
        job: impl FnOnce(oneshot::Sender<DomainResult<T>>) -> Job,
    ) -> DomainResult<T> {
        let stopped = || DomainError::internal("mcp.files.stopped", "The files are gone");
        let (sender, answer) = oneshot::channel();
        self.0.send(job(sender)).map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }
}

#[async_trait]
impl Files for Remote {
    async fn read(&self, attachment: &Attachment) -> DomainResult<Vec<u8>> {
        let attachment = attachment.clone();
        self.ask(|answer| Job::Read(attachment, answer)).await
    }

    async fn add(
        &self,
        _: Uuid,
        scope: WorkScope,
        file: NewFile,
        _: Timestamp,
    ) -> DomainResult<Attachment> {
        self.ask(|answer| Job::Add(scope, file, answer)).await
    }
}

struct Client<'a> {
    services: &'a Services,
    owner: Uuid,
    writable: bool,
    grant: McpGrant,
    log: &'a Session,
}

#[async_trait]
impl Connection for Client<'_> {
    fn log(&self) -> &dyn ChangeLog {
        self.log
    }

    fn services(&self) -> &Services {
        self.services
    }

    fn owner(&self) -> Uuid {
        self.owner
    }

    fn writable(&self) -> bool {
        self.writable
    }

    async fn grant(&self) -> std::result::Result<McpGrant, RpcError> {
        Ok(self.grant.clone())
    }
}

/// An unlocked encrypted account.
pub struct Device<S> {
    engine: Engine<S>,
    services: Services,
    jobs: Mutex<mpsc::UnboundedReceiver<Job>>,
    owner: Uuid,
    access: Access,
    changes: Changes,
    keys: Keys,
}

async fn refused(fault: Fault) -> Error {
    if let Fault::Vault(error) = fault {
        return error.into();
    }
    match fault.code().as_str() {
        "OFFLINE" => Error::Offline,
        "ACCOUNT_NOT_ENCRYPTED" => Error::NotEncrypted,
        "ENCRYPTION_LOCKED" => Error::Locked,
        "UNAUTHORIZED" => Error::Expired,
        _ => Error::Refused(fault.message().await),
    }
}

async fn as_domain(fault: Fault) -> DomainError {
    match fault {
        Fault::Domain(error) => error,
        fault => {
            let code = fault.code();
            DomainError::business_rule(refused(fault).await.to_string(), code)
        }
    }
}

impl<S: Server> Device<S> {
    /// Downloads and opens the records. `seen` is the last [`Device::seen`] of this computer.
    /// Never treats the account as one without encryption.
    pub async fn open(
        server: S,
        me: Me,
        keys: Keys,
        seen: Option<Seen>,
        access: Access,
        changes: Changes,
    ) -> Result<Self> {
        let owner = me.id;
        let engine = match Engine::open(server, me, keys.clone(), seen).await {
            Ok(engine) => engine,
            // Turning encryption off deletes the vault.
            Err(Fault::Refused(reply)) if reply.status == 404 => return Err(Error::NotEncrypted),
            Err(fault) => return Err(refused(fault).await),
        };
        match engine.is_encrypted().await {
            Ok(true) => {}
            Ok(false) => return Err(Error::NotEncrypted),
            Err(fault) => return Err(refused(fault).await),
        }
        let (sender, jobs) = mpsc::unbounded_channel();
        let planning = engine.services();
        let services = Services {
            sharing: Arc::clone(&planning.sharing),
            people: Arc::new(planning.people.clone()),
            projects: Arc::clone(&planning.projects),
            goals: Arc::clone(&planning.goals),
            work: Arc::clone(&planning.work),
            dependencies: Arc::clone(&planning.dependencies),
            fields: Arc::clone(&planning.fields),
            views: Arc::clone(&planning.views),
            labels: Arc::clone(&planning.labels),
            search: Arc::clone(&planning.search),
            attachments: planning
                .attachments
                .as_ref()
                .map(|attachments| Arc::clone(&attachments.service)),
            files: Some(Arc::new(Remote(sender))),
            taskies: Arc::clone(&planning.taskies),
            backups: None,
        };
        Ok(Self {
            engine,
            services,
            jobs: Mutex::new(jobs),
            owner,
            access,
            changes,
            keys,
        })
    }

    /// Keep this after every answer.
    pub async fn seen(&self) -> Result<Seen> {
        match self.engine.seen().await {
            Ok(seen) => Ok(seen),
            Err(fault) => Err(refused(fault).await),
        }
    }

    fn grant(&self) -> McpGrant {
        let selected = self.access.projects.as_ref();
        let mut projects = self.engine.assistant_projects();
        projects.retain(|id| selected.is_none_or(|selected| selected.contains(id)));
        McpGrant {
            projects,
            every_project: selected.is_none(),
            allow_destructive: self.access.destructive,
        }
    }

    /// Answers a request on the newest records.
    pub async fn answer(&self, request: Request) -> Result<Value> {
        if let Err(fault) = self.engine.sync().await {
            return Err(refused(fault).await);
        }
        let log = Session::new(self.changes.clone(), self.keys.clone());
        let tool = request.tool();
        let is_change = tool.is_some_and(|tool| tool.access != Kind::Read);
        // The engine sends a file and its record as a change of their own.
        let result = if is_change && tool.is_some_and(|tool| tool.name != "add_attachment") {
            let run = async || {
                let answer = respond(&self.client(&log), request.clone()).await;
                let is_done = answer["result"]["isError"] == false;
                (answer, is_done)
            };
            self.engine.change(run).await
        } else {
            Ok(self.respond_with_files(&request, &log).await)
        };
        match result {
            Ok(answer) => {
                if let Err(error) = log.save() {
                    tracing::error!(%error, "mcp.changes.save.failed");
                }
                Ok(answer)
            }
            // It stays `started` in the log, because a part of it may have arrived.
            Err(fault) => Err(refused(fault).await),
        }
    }

    /// Only the explicit owner command uses this path. AI requests go through answer.
    pub async fn undo(&self, change: Uuid) -> Result<u64> {
        if let Err(fault) = self.engine.sync().await {
            return Err(refused(fault).await);
        }
        let log = Session::new(self.changes.clone(), self.keys.clone());
        let run = async || {
            let grant = McpGrant {
                projects: self.engine.owned_projects(),
                every_project: true,
                allow_destructive: true,
            };
            let toolbox = Toolbox {
                services: &self.services,
                owner: self.owner,
                grant: &grant,
                writable: true,
                now: Timestamp::now(),
                log: &log,
            };
            let result = async {
                let tool = toolbox.find("undo_change")?;
                toolbox.call(tool, json!({"changeId":change})).await
            }
            .await;
            let saved = result.is_ok();
            (result, saved)
        };
        let answer = match self.engine.change(run).await {
            Ok(answer) => answer,
            Err(fault) => return Err(refused(fault).await),
        };
        if let Err(error) = log.save() {
            tracing::error!(%error, "mcp.changes.save.failed");
        }
        let answer =
            answer.map_err(|error| Error::refused(milestones_tools::rpc::explain(&error)))?;
        answer.record["skipped"].as_u64().ok_or(Error::Answer)
    }

    fn client<'a>(&'a self, log: &'a Session) -> Client<'a> {
        Client {
            services: &self.services,
            owner: self.owner,
            writable: self.access.write,
            grant: self.grant(),
            log,
        }
    }

    async fn respond_with_files(&self, request: &Request, log: &Session) -> Value {
        let client = self.client(log);
        let mut jobs = self.jobs.lock().await;
        let answer = respond(&client, request.clone());
        tokio::pin!(answer);
        loop {
            tokio::select! {
                answer = &mut answer => return answer,
                Some(job) = jobs.recv() => run(&self.engine, job).await,
            }
        }
    }
}

async fn run<S: Server>(engine: &Engine<S>, job: Job) {
    // The tool that asked waits for the answer.
    match job {
        Job::Read(attachment, answer) => {
            let result = match engine.read_attachment(&attachment).await {
                Ok(bytes) => Ok(bytes),
                Err(fault) => Err(as_domain(fault).await),
            };
            let _ = answer.send(result);
        }
        Job::Add(scope, file, answer) => {
            let added = engine
                .attach_to_task(scope, &file.name, &file.media_type, &file.bytes)
                .await;
            let result = match added {
                Ok(attachment) => Ok(attachment),
                Err(fault) => Err(as_domain(fault).await),
            };
            let _ = answer.send(result);
        }
    }
}
