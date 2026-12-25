//! A device with a divergent private history may export its old planning data independently.
//! Never apply it to the active store or ask the server to resolve a past sharing relationship.

use std::collections::HashSet;
use std::io::Cursor;

use milestones_backup::{Writer, merge};
use milestones_contracts::sealed::SealedRecordDto;
use milestones_core::Role;
use milestones_core::domains::sealed::RecordKind;
use milestones_device::Store;
use milestones_device::spaces::Space;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::engine::Engine;
use crate::fault::Fault;
use crate::server::Server;
use crate::sync::open_record;

const LIMIT: usize = 64 * 1024 * 1024;

fn changed() -> Fault {
    Fault::rule(
        "The earlier copy changed or is unavailable. Download it again before continuing.",
        "RECOVERY_CHANGED",
    )
}

fn incomplete() -> Fault {
    Fault::rule(
        "This device could not verify an archive of the earlier copy. Keep the saved records and check another device.",
        "RECOVERY_INCOMPLETE",
    )
}

fn receipt(account: Uuid, history: Uuid, rows: &[SealedRecordDto]) -> Result<String, Fault> {
    if rows.is_empty() || rows.len() > 100_000 {
        return Err(incomplete());
    }
    let mut remaining = LIMIT;
    let mut hash = Sha256::new()
        .chain_update(account.as_bytes())
        .chain_update(history.as_bytes());
    for row in rows {
        let bytes = serde_json::to_vec(row)?;
        remaining = remaining.checked_sub(bytes.len()).ok_or_else(incomplete)?;
        hash.update(bytes);
    }
    Ok(hex::encode(hash.finalize()))
}

impl<S: Server> Engine<S> {
    /// This is a readable, merge-only archive of the private planning records on this device.
    /// No file bytes, account keys, comments or shared spaces go into it.
    pub async fn previous_backup(&self) -> Result<(Vec<u8>, String), Fault> {
        let state = self.lock().await;
        let history = state.private_fork().ok_or_else(changed)?;
        let account = self.account();
        let rows = self.server.kept(account).await;
        let receipt = receipt(account, history, &rows)?;
        let old = Store::default();
        old.set_spaces(
            vec![Space {
                id: account,
                owner: account,
                account,
                role: Role::Owner,
                target: None,
                members: Vec::new(),
            }],
            Vec::new(),
        );
        let mut required = HashSet::new();
        for row in &rows {
            let Some(content) = &row.content else {
                continue;
            };
            let kind = row.kind.parse::<RecordKind>().map_err(|_| incomplete())?;
            if matches!(
                kind,
                RecordKind::Goal | RecordKind::Project | RecordKind::Work
            ) {
                required.insert(row.id);
            }
            if matches!(
                kind,
                RecordKind::Attachment
                    | RecordKind::Comment
                    | RecordKind::StatusUpdate
                    | RecordKind::Chat
                    | RecordKind::Inbox
            ) {
                continue;
            }
            let keys = state.ring.key(&content.kid).map_err(|_| incomplete())?;
            let plain = open_record(keys, account, row).map_err(|_| incomplete())?;
            old.load([(kind.as_str(), row.id, Some(plain.as_bytes()))])
                .map_err(|_| incomplete())?;
            if !old.belongs(kind.as_str(), row.id, account, account) {
                return Err(incomplete());
            }
        }
        let backup = old
            .back_up(account, None, false)
            .map_err(|_| incomplete())?;
        if !backup.omissions.is_empty() {
            return Err(incomplete());
        }
        let archive = Writer::new(Cursor::new(Vec::new()))
            .finish(backup.rows, None, false)
            .map_err(|_| incomplete())?
            .into_inner();
        if archive.len() > LIMIT {
            return Err(incomplete());
        }
        let (preview, plan) = merge::plan(Cursor::new(&archive[..]), account, |_, _| Ok(None))
            .map_err(|_| incomplete())?;
        for (_, record) in plan.records() {
            required.remove(&record.id());
        }
        if !required.is_empty() || preview.full_digest.is_some() {
            return Err(incomplete());
        }
        Ok((archive, receipt))
    }

    /// Only on explicit confirmation after the preceding download. A conflicting tab must not
    /// lose its copy between this check and the storage transaction.
    pub async fn accept_server_copy(&self, reviewed: &str) -> Result<(), Fault> {
        let mut state = self.lock().await;
        let history = state.private_fork().ok_or_else(changed)?;
        let account = self.account();
        let rows = self.server.kept(account).await;
        if receipt(account, history, &rows)? != reviewed
            || !self.server.forget_reviewed(account, &rows).await
        {
            return Err(changed());
        }
        state.accepted_server_copy();
        Ok(())
    }
}
