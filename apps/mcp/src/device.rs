use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_client::{Engine, Fault, Me, Seen, Server};
use milestones_core::domains::mcp::{McpGrant, McpOutcome};
use milestones_core::{Attachment, DomainError, DomainResult, WorkScope};
use milestones_tools::rpc::{Backups, Connection, Request, RpcError, respond};
use milestones_tools::{Access as Kind, ChangeLog, Files, NewFile, Services, Toolbox};
use rsauth::vault::Keys;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot};
use uuid::Uuid;

use crate::backups::LocalBackups;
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
    CreateBackup(bool, oneshot::Sender<BackupReply>),
    GetBackup(oneshot::Sender<BackupReply>),
}

type BackupReply = std::result::Result<Value, &'static str>;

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

#[async_trait]
impl Backups for Remote {
    async fn create(&self, include_attachments: bool) -> BackupReply {
        self.backup(|answer| Job::CreateBackup(include_attachments, answer))
            .await
    }

    async fn latest(&self) -> BackupReply {
        self.backup(Job::GetBackup).await
    }
}

impl Remote {
    async fn backup(
        &self,
        job: impl FnOnce(oneshot::Sender<BackupReply>) -> Job + Send,
    ) -> BackupReply {
        let (sender, answer) = oneshot::channel();
        const UNAVAILABLE: &str = "Local backups are unavailable.";
        self.0.send(job(sender)).map_err(|_| UNAVAILABLE)?;
        answer.await.map_err(|_| UNAVAILABLE)?
    }
}

struct Client<'a> {
    services: &'a Services,
    backups: Option<&'a Remote>,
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

    fn backups(&self) -> Option<&dyn Backups> {
        self.backups.map(|remote| remote as &dyn Backups)
    }
}

/// An unlocked encrypted account.
pub struct Device<S> {
    engine: Engine<S>,
    services: Services,
    jobs: Mutex<mpsc::UnboundedReceiver<Job>>,
    remote: Arc<Remote>,
    backups: Option<Arc<LocalBackups>>,
    owner: Uuid,
    access: Access,
    changes: Changes,
    keys: Keys,
}

pub(crate) async fn refused(fault: Fault) -> Error {
    if let Fault::Vault(error) = fault {
        return error.into();
    }
    match fault.code().as_str() {
        "OFFLINE" => Error::Offline,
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
        let engine = match Engine::connect(server, me, Some(keys), seen).await {
            Ok(engine) => engine,
            Err(fault) => return Err(refused(fault).await),
        };
        let keys = engine.keys().await;
        let (sender, jobs) = mpsc::unbounded_channel();
        let remote = Arc::new(Remote(sender));
        let services = Services::from_planning(engine.services(), Some(remote.clone()));
        Ok(Self {
            engine,
            services,
            jobs: Mutex::new(jobs),
            remote,
            backups: None,
            owner,
            access,
            changes,
            keys,
        })
    }

    pub(crate) fn with_backups(mut self, backups: Option<LocalBackups>) -> Self {
        self.backups = backups.map(Arc::new);
        self
    }

    /// Keep this after every answer.
    pub async fn seen(&self) -> Seen {
        self.engine.seen().await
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
                let answer = respond(&self.client(&log, false), request.clone()).await;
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

    fn client<'a>(&'a self, log: &'a Session, offer_backups: bool) -> Client<'a> {
        Client {
            services: &self.services,
            backups: offer_backups.then_some(self.remote.as_ref()),
            owner: self.owner,
            writable: self.access.write,
            grant: self.grant(),
            log,
        }
    }

    async fn respond_with_files(&self, request: &Request, log: &Session) -> Value {
        let offer_backups = self.backups.is_some()
            && self
                .engine
                .can_back_up_for_assistant(self.access.projects.as_deref())
                .await;
        let client = self.client(log, offer_backups);
        let mut jobs = self.jobs.lock().await;
        let answer = respond(&client, request.clone());
        tokio::pin!(answer);
        loop {
            tokio::select! {
                answer = &mut answer => return answer,
                Some(job) = jobs.recv() => self.run(job, log).await,
            }
        }
    }

    async fn create_backup(&self, include_attachments: bool, log: &Session) -> BackupReply {
        let backups = Arc::clone(self.backups.as_ref().ok_or("Local backups are off.")?);
        const LOG_ERROR: &str = "Could not record the local backup in the change log.";
        let change = log
            .start("create_backup", None)
            .await
            .map_err(|_| LOG_ERROR)?;
        let result = async {
            let password = backups.password()?;
            let prepared = self
                .engine
                .back_up_for_assistant(
                    self.access.projects.as_deref(),
                    include_attachments,
                    password.as_ref().map(|value| value.to_string()),
                )
                .await
                .map_err(|_| "Could not prepare a whole-account backup.")?;
            const INTERRUPTED: &str = "The local backup stopped before it could be verified.";
            const SCOPE_CHANGED: &str =
                "Whole-account backup access could not be confirmed. Try the backup again.";
            let writer = Arc::clone(&backups);
            let pending = tokio::task::spawn_blocking(move || writer.prepare(prepared, password))
                .await
                .map_err(|_| INTERRUPTED)??;
            let (projects, covers_account) = self
                .engine
                .current_backup_scope(self.access.projects.as_deref())
                .await
                .map_err(|_| SCOPE_CHANGED)?;
            if !covers_account || !pending.matches_projects(&projects) {
                return Err(SCOPE_CHANGED);
            }
            tokio::task::spawn_blocking(move || backups.publish(pending))
                .await
                .map_err(|_| INTERRUPTED)?
        }
        .await;
        let outcome = if result.is_ok() {
            McpOutcome::Succeeded
        } else {
            McpOutcome::Failed
        };
        log.finish(change, None, outcome, None)
            .await
            .map_err(|_| LOG_ERROR)?;
        log.save().map_err(|_| LOG_ERROR)?;
        result
    }

    async fn latest_backup(&self) -> BackupReply {
        let backups = Arc::clone(self.backups.as_ref().ok_or("Local backups are off.")?);
        const UNAVAILABLE: &str = "Whole-account backup access could not be verified.";
        let (projects, covers_account) = self
            .engine
            .current_backup_scope(self.access.projects.as_deref())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !covers_account {
            return Err(UNAVAILABLE);
        }
        tokio::task::spawn_blocking(move || backups.latest(&projects))
            .await
            .map_err(|_| "The newest backup could not be verified.")?
    }

    async fn run(&self, job: Job, log: &Session) {
        // The tool that asked waits for the answer.
        match job {
            Job::Read(attachment, answer) => {
                let result = match self.engine.read_attachment(&attachment).await {
                    Ok(bytes) => Ok(bytes),
                    Err(fault) => Err(as_domain(fault).await),
                };
                let _ = answer.send(result);
            }
            Job::Add(scope, file, answer) => {
                let added = self
                    .engine
                    .attach_to_task(scope, &file.name, &file.media_type, &file.bytes)
                    .await;
                let result = match added {
                    Ok(attachment) => Ok(attachment),
                    Err(fault) => Err(as_domain(fault).await),
                };
                let _ = answer.send(result);
            }
            Job::CreateBackup(include, answer) => {
                let _ = answer.send(Box::pin(self.create_backup(include, log)).await);
            }
            Job::GetBackup(answer) => {
                let _ = answer.send(self.latest_backup().await);
            }
        }
    }
}
