//! Turning encryption on and off, and replacing the key. The server changes a whole account in one
//! request, so stopping anywhere leaves it as it was or finished; every step can run again.

use std::collections::HashMap;

use milestones_contracts::sealed::{
    DisableEncryptionRequest, EnableEncryptionRequest, EnvelopeDto, FirstSealedDto, PlainRecordDto,
    PlainRecordsDto,
};
use milestones_core::domains::sealed::RecordKind;
use rsauth::vault::{Keys, Slot};
use serde_json::Value;
use uuid::Uuid;

use crate::engine::{Engine, Me, require_recovery};
use crate::fault::Fault;
use crate::files::seal_file;
use crate::keys::{GROUPS, Seen, VAULT, seal};
use crate::random;
use crate::server::{Api, Server};
use crate::state::State;
use crate::sync::SEALED;

const ATTACHMENT: &str = "attachment";
const ATTEMPTS: usize = 3;

#[derive(serde::Deserialize)]
struct Next {
    epoch: i64,
}

#[derive(serde::Deserialize)]
struct Membership {
    id: Uuid,
    manager: bool,
}

/// Points the row of an attachment to another copy of its file.
fn set_file(content: &mut Value, file: Uuid, key: Option<String>) -> Result<(), Fault> {
    let place = content
        .pointer_mut("/item/file_id")
        .ok_or_else(|| Fault::Answer("an attachment without a file".to_owned()))?;
    *place = Value::from(file.to_string());
    content["key"] = Value::from(key);
    Ok(())
}

fn file_of(content: &Value) -> Result<Uuid, Fault> {
    let file = content.pointer("/item/file_id").and_then(Value::as_str);
    file.and_then(|file| file.parse().ok())
        .ok_or_else(|| Fault::Answer("an attachment without a file".to_owned()))
}

fn is_missing_vault(fault: &Fault) -> bool {
    fault.is_missing()
}

impl<S: Server> Engine<S> {
    /// Turns encryption on with new `keys`. `slots` are the ways to unlock them, a recovery key
    /// among them.
    ///
    /// Once the vault exists, an interrupted start continues with [`Engine::open`].
    pub async fn start(server: S, me: Me, keys: Keys, slots: Vec<Slot>) -> Result<Self, Fault> {
        require_recovery(&slots.iter().map(|slot| slot.kind).collect::<Vec<_>>())?;
        let api = Api(&server);
        let Next { epoch } = api.get(format!("{VAULT}/next")).await?;
        let vault = keys.create(slots, epoch)?;
        api.send("POST", VAULT, &vault).await?;
        let engine = {
            let seen = Seen {
                epoch,
                ..Seen::default()
            };
            Self::open(server, me, keys, Some(seen)).await?
        };
        engine.enable().await?;
        Ok(engine)
    }

    /// Seals everything the account has.
    pub async fn enable(&self) -> Result<(), Fault> {
        let mut files = HashMap::new();
        for attempt in 1.. {
            match self.enable_once(&mut files).await {
                Ok(()) => break,
                Err(fault) if fault.is_behind() && attempt < ATTEMPTS => {}
                Err(fault) => return Err(fault),
            }
        }
        self.start_up().await
    }

    async fn enable_once(&self, files: &mut HashMap<Uuid, (Uuid, String)>) -> Result<(), Fault> {
        let api = self.api();
        let account = self.account();
        let plain: PlainRecordsDto = api.get(format!("{SEALED}/plain")).await?;
        let keys = self.lock().await.ring.current.clone();
        let mut records = Vec::with_capacity(plain.records.len());
        for PlainRecordDto {
            kind,
            id,
            mut content,
        } in plain.records
        {
            let mut file_id = None;
            if kind == ATTACHMENT {
                let old = file_of(&content)?;
                let (file, key) = match files.get(&old) {
                    Some(sealed) => sealed.clone(),
                    None => {
                        let bytes = api.download(format!("{SEALED}/plain-files/{old}")).await?;
                        let (key, sealed) = seal_file(id, &bytes)?;
                        let path = format!("{SEALED}/spaces/{account}/files");
                        let file = api.upload(path, sealed).await?;
                        files.insert(old, (file, key.clone()));
                        (file, key)
                    }
                };
                set_file(&mut content, file, Some(key))?;
                file_id = Some(file);
            }
            let sealed = seal(&keys, account, &kind, id, 1, &content.to_string())?;
            records.push(FirstSealedDto {
                kind,
                id,
                content: EnvelopeDto {
                    kid: sealed.kid,
                    sealed: sealed.sealed,
                },
                file_id,
            });
        }
        let request = EnableEncryptionRequest {
            fingerprint: plain.fingerprint,
            records,
        };
        api.send("POST", format!("{SEALED}/enable"), &request)
            .await
            .map(drop)
    }

    /// Turns encryption off: puts everything back in plaintext, then deletes the vault. An
    /// interrupted run continues with another one.
    pub async fn disable(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        let mut files = HashMap::new();
        for attempt in 1.. {
            if !self.is_encrypted().await? {
                break;
            }
            match self.disable_once(&mut state, &mut files).await {
                Ok(()) => break,
                Err(fault) if fault.is_behind() && attempt < ATTEMPTS => {}
                Err(fault) => return Err(fault),
            }
        }
        self.delete_vault(&mut state).await
    }

    async fn disable_once(
        &self,
        state: &mut State,
        files: &mut HashMap<Uuid, Uuid>,
    ) -> Result<(), Fault> {
        let api = self.api();
        self.update(state).await?;
        state.require_recovered()?;
        if state.spaces.values().any(|held| held.is_shared()) || !state.closed.is_empty() {
            return Err(Fault::rule(
                "Stop sharing and leave everything that others share with you first.",
                "SHARING_ACTIVE",
            ));
        }
        if state.has_unreadable() {
            return Err(Fault::rule(
                "Some of your data cannot be decrypted, so it would be lost.",
                "RECORDS_UNREADABLE",
            ));
        }
        if self.store.orphaned_tasks(self.account()) > 0 {
            return Err(Fault::rule(
                "Some tasks have no readable project. Recover them before turning encryption off.",
                "TASKS_ORPHANED",
            ));
        }
        if self.store.has_retained_goal_attachments(self.account()) {
            return Err(Fault::rule(
                "Some files belong to deleted goals. Keep encryption on and preserve this account until you recover those files.",
                "ATTACHMENTS_ORPHANED",
            ));
        }
        let mut records = Vec::new();
        for (kind, id) in state.own_records() {
            // The server already has its own inbox. Device-only state stays private.
            if kind == RecordKind::Inbox.as_str() {
                continue;
            }
            let row = self
                .store
                .content(kind, id)?
                .ok_or_else(|| Fault::Answer(format!("the {kind} {id} is missing")))?;
            let mut content: Value = serde_json::from_slice(&row.bytes)?;
            if let Some(file) = row.file {
                let plain = match files.get(&file) {
                    Some(plain) => *plain,
                    None => {
                        let bytes = self.read_file(id, file).await?;
                        let path = state.observed_path(&format!("{SEALED}/plain-files"))?;
                        let plain = api.upload(path, bytes).await?;
                        files.insert(file, plain);
                        plain
                    }
                };
                set_file(&mut content, plain, None)?;
            }
            records.push(PlainRecordDto {
                kind: kind.to_owned(),
                id,
                content,
            });
        }
        let request = DisableEncryptionRequest {
            history: state.account_history()?,
            seq: state.position(),
            records,
        };
        api.send("POST", format!("{SEALED}/disable"), &request)
            .await?;
        api.0.drop_kept(self.account()).await;
        Ok(())
    }

    async fn delete_vault(&self, state: &mut State) -> Result<(), Fault> {
        let api = self.api();
        // Groups without a space are left over from interrupted changes.
        let groups: Vec<Membership> = api.list(GROUPS.to_owned()).await?;
        for Membership { id, manager } in groups {
            if manager {
                api.act("DELETE", format!("{GROUPS}/{id}")).await?;
            } else {
                api.act("POST", format!("{GROUPS}/{id}/leave")).await?;
            }
        }
        let header = match self.read_vault(state).await {
            Ok(header) => header,
            Err(fault) if is_missing_vault(&fault) => return Ok(()),
            Err(fault) => return Err(fault),
        };
        let request = state.ring.current.disable(&header, Some(state.epoch))?;
        api.send("POST", format!("{VAULT}/disable"), &request)
            .await
            .map(drop)
    }

    /// Replaces the key of the account. Every device has to be unlocked again, with one of the new
    /// `slots`. The files keep their own keys.
    ///
    /// An interrupted replacement continues with the next [`Engine::open`].
    pub async fn replace_key(&self, keys: Keys, slots: Vec<Slot>) -> Result<(), Fault> {
        require_recovery(&slots.iter().map(|slot| slot.kind).collect::<Vec<_>>())?;
        let api = self.api();
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        state.require_recovered()?;
        let header = self.read_vault(&mut state).await?;
        let (request, header) = keys.rotate(
            &mut random,
            &state.ring.current,
            &header,
            slots,
            Some(state.epoch),
        )?;
        api.send("POST", format!("{VAULT}/rotate"), &request)
            .await?;
        state.ring.replace(keys);
        state.settled = None;
        state.epoch = header.epoch;
        let State { circle, ring, .. } = &mut *state;
        circle.store(&api, ring).await?;
        state.reseal(&api, &self.store).await
    }
}
