//! Attachments. Each file has a key of its own, which is in the sealed record together with its
//! name.

use axum::response::IntoResponse;
use jiff::Timestamp;
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentRepository, AttachmentScope, AttachmentTarget,
    DomainError, Edit, Record, Role, Shared, WorkParent, WorkScope, stale,
};
use milestones_planning::attachments::{created, validate_name};
use rsauth::vault::Keys;
use serde::Serialize;
use uuid::Uuid;

use crate::engine::Engine;
use crate::fault::Fault;
use crate::random;
use crate::server::{Reply, Server};
use crate::state::State;
use crate::sync::{SEALED, Upload, shared};

const FILE: &str = "milestones/file/v1";

/// A decrypted file.
#[derive(Clone, Debug)]
pub struct Download {
    pub file_name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// The local name and ID of a private goal attachment available to download.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetainedGoalAttachment {
    pub id: Uuid,
    pub file_name: String,
    pub revision: String,
    pub history: Uuid,
}

fn private_goal_file(state: &State, item: &Attachment) -> bool {
    let AttachmentTarget::Goal(goal) = item.target() else {
        return false;
    };
    state.has_usable_private_record(RecordKind::Goal, goal)
        && state.has_usable_private_record(RecordKind::Attachment, item.id())
}

/// The key of the file, and the file sealed with it.
pub(crate) fn seal_file(attachment: Uuid, bytes: &[u8]) -> Result<(String, Vec<u8>), Fault> {
    let keys = Keys::generate(&mut random);
    let sealed = keys.seal_file(&mut random, FILE, &attachment.to_string(), bytes)?;
    Ok((keys.export().to_string(), sealed))
}

pub(crate) fn open_file(key: &str, attachment: Uuid, sealed: &[u8]) -> Result<Vec<u8>, Fault> {
    let bytes = Keys::import(key)?.open_file(FILE, &attachment.to_string(), sealed)?;
    Ok(bytes.to_vec())
}

/// Reads `/api/v1/…/attachments` and `/api/v1/…/attachments/{id}`.
fn read_path(path: &str) -> Result<(Shared, AttachmentScope, Option<Uuid>), Fault> {
    let missing = || Fault::from(DomainError::not_found("Attachment", path.to_owned()));
    let id = |text: &str| text.parse::<Uuid>().map_err(|_| missing());
    let path = path.split('?').next().unwrap_or_default();
    let parts: Vec<&str> = path
        .strip_prefix("/api/v1/")
        .ok_or_else(missing)?
        .split('/')
        .collect();
    let end = parts
        .iter()
        .position(|part| *part == "attachments")
        .ok_or_else(missing)?;
    let (target, scope) = match parts[..end] {
        ["goals", goal] => {
            let goal = id(goal)?;
            (Shared::Goal(goal), AttachmentScope::Goal(goal))
        }
        ["projects", project, "tasks", task] => {
            let project = id(project)?;
            let work = WorkScope {
                parent: WorkParent::Project(project),
                item_id: id(task)?,
            };
            (Shared::Project(project), AttachmentScope::Work(work))
        }
        ["projects", project, "tasks", task, "subtasks", subtask] => {
            let project_id = id(project)?;
            let work = WorkScope {
                parent: WorkParent::Task {
                    project_id,
                    task_id: id(task)?,
                },
                item_id: id(subtask)?,
            };
            (Shared::Project(project_id), AttachmentScope::Work(work))
        }
        _ => return Err(missing()),
    };
    let item = match parts[end + 1..] {
        [] => None,
        [item] => Some(id(item)?),
        _ => return Err(missing()),
    };
    Ok((target, scope, item))
}

impl<S: Server> Engine<S> {
    /// Encrypts and attaches a file. `path` is the route of the list, and the answer is the one of
    /// the ordinary upload.
    pub async fn upload(&self, path: &str, name: &str, media_type: &str, bytes: &[u8]) -> Reply {
        match self.attach(path, name, media_type, bytes).await {
            Ok(reply) => reply,
            Err(fault) => fault.into_reply().await,
        }
    }

    async fn attach(
        &self,
        path: &str,
        name: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<Reply, Fault> {
        let (target, scope, _) = read_path(path)?;
        let item = self
            .add_file(target, scope, name, media_type, bytes)
            .await?;
        Ok(Reply::read(created(scope, &item).into_response()).await)
    }

    async fn add_file(
        &self,
        target: Shared,
        scope: AttachmentScope,
        name: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<Attachment, Fault> {
        if validate_name(name).is_err() {
            return Err(DomainError::validation("Enter a file name without a path.")
                .with_field("fileName")
                .into());
        }
        let access = self
            .services
            .sharing
            .access(self.account(), target, Role::Editor)
            .await?;
        let mut state = self.lock().await;
        state.require_current_key(&self.api()).await?;
        let id = milestones_core::clock::identifier();
        let (key, sealed) = seal_file(id, bytes)?;
        let space = state
            .spaces
            .values()
            .find(|held| held.info.target.map(shared) == Some(target))
            .map_or(self.account(), |held| held.info.id);
        let file = self
            .api()
            .upload(
                state.observed_path(&format!("{SEALED}/spaces/{space}/files"))?,
                sealed,
            )
            .await?;
        let fields = AttachmentFields {
            file_name: name.to_owned(),
            media_type: media_type.to_owned(),
            byte_size: bytes.len() as u64,
        };
        self.commit(&mut state, async || {
            let now = milestones_core::clock::now();
            let at = Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now);
            let record = Record::new(access.owner, Some(id), at)?;
            let item = Attachment::restore_stored(record, scope.target(), fields.clone(), file)?;
            self.store.add_file_key(file, key.clone());
            self.store.create(access.owner, scope, &item).await?;
            Ok(item)
        })
        .await
    }

    /// Encrypts a file and attaches it to a task.
    pub async fn attach_to_task(
        &self,
        work: WorkScope,
        name: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> Result<Attachment, Fault> {
        let target = Shared::Project(work.parent.project_id());
        self.add_file(target, work.into(), name, media_type, bytes)
            .await
    }

    /// Downloads and decrypts the file of an attachment.
    pub async fn read_attachment(&self, item: &Attachment) -> Result<Vec<u8>, Fault> {
        self.read_file(item.record().id(), item.file_id()).await
    }

    /// Downloads and decrypts the file behind the route of an attachment.
    pub async fn download(&self, path: &str) -> Result<Download, Fault> {
        let (target, scope, id) = read_path(path)?;
        let id = id.ok_or_else(|| DomainError::not_found("Attachment", path.to_owned()))?;
        let access = self
            .services
            .sharing
            .access(self.account(), target, Role::Viewer)
            .await?;
        let item = AttachmentRepository::get(&self.store, access.owner, scope, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Attachment", id.to_string()))?;
        Ok(Download {
            file_name: item.file_name().to_owned(),
            media_type: item.media_type().to_owned(),
            bytes: self.read_file(id, item.file_id()).await?,
        })
    }

    /// Lists locally readable files left behind by a confirmed private goal deletion.
    pub async fn retained_goal_attachments(&self) -> Result<Vec<RetainedGoalAttachment>, Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let history = state.account_history()?;
        Ok(self
            .store
            .retained_goal_attachments(self.account())
            .into_iter()
            .filter(|item| private_goal_file(&state, item))
            .map(|item| RetainedGoalAttachment {
                id: item.id(),
                file_name: item.file_name().to_owned(),
                revision: item.record().revision().to_string(),
                history,
            })
            .collect())
    }

    /// Downloads a copy from the private space without changing the attachment or its goal.
    pub async fn download_retained_goal_attachment(&self, id: Uuid) -> Result<Download, Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let item = self
            .store
            .retained_goal_attachment(self.account(), id)
            .filter(|item| private_goal_file(&state, item))
            .ok_or_else(|| DomainError::not_found("Attachment", id.to_string()))?;
        Ok(Download {
            file_name: item.file_name().to_owned(),
            media_type: item.media_type().to_owned(),
            bytes: self.read_attachment(&item).await?,
        })
    }

    /// Removes the retained file whose revision and history the owner confirmed.
    pub async fn remove_retained_goal_attachment(
        &self,
        id: Uuid,
        expected_revision: i64,
        history: Uuid,
    ) -> Result<(), Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let owner = self.account();
        let now = milestones_core::clock::now();
        let at = Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now);
        self.commit_in(&mut state, Upload::Action, async |state| {
            if state.account_history()? != history {
                return Err(stale().into());
            }
            self.store
                .retained_goal_attachment(owner, id)
                .filter(|item| private_goal_file(state, item))
                .ok_or_else(|| DomainError::not_found("Attachment", id.to_string()))?;
            self.store.remove_retained_goal_attachment(Edit {
                owner,
                actor: owner,
                id,
                expected_revision,
                at,
            })?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn read_file(&self, attachment: Uuid, file: Uuid) -> Result<Vec<u8>, Fault> {
        let key = self
            .store
            .file_key(file)
            .ok_or_else(|| DomainError::not_found("File", file.to_string()))?;
        let sealed = self
            .api()
            .download(format!("{SEALED}/files/{file}"))
            .await?;
        open_file(&key, attachment, &sealed)
    }
}
