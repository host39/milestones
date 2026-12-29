//! What the server lost, for example because it was restored from a backup.

use std::collections::HashSet;

use milestones_contracts::sealed::SealedRecordDto;
use milestones_core::domains::sealed::RecordKind;
use milestones_device::Store;
use uuid::Uuid;

use crate::fault::Fault;
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::state::State;
use crate::sync::read::open_record;
use crate::sync::send::{Outgoing, Upload};
use crate::sync::{Copy, FILES_PER_SYNC, Held, Resent};

impl State {
    /// Sends what the server lost, for example because it was restored from a backup.
    pub async fn send_again<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        let mut outgoing = Vec::new();
        let mut files = Vec::new();
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        for lost in self.resent.clone() {
            if !seen.insert((lost.space, lost.key, lost.version)) {
                continue;
            }
            let Some(change) = self.recovered(store, &lost) else {
                continue;
            };
            if !change.keep || lost.key.0 != RecordKind::Attachment.as_str() {
                outgoing.push(change);
            } else if !lost.missing && files.len() < FILES_PER_SYNC {
                files.push((lost, change));
            } else {
                pending.push(lost);
            }
        }
        self.send_all(api, store, &outgoing, Upload::Maintenance)
            .await?;
        for (lost, file) in files {
            if !self.send_file(api, store, &lost, file).await? {
                pending.push(Resent {
                    missing: true,
                    ..lost
                });
            }
        }
        self.resent = pending;
        for held in self.spaces.values_mut() {
            if held.copy == Copy::Outdated
                && !self.resent.iter().any(|lost| lost.space == held.info.id)
            {
                api.0.drop_kept(held.info.id).await;
                held.copy = Copy::Dropped;
            }
        }
        Ok(())
    }

    /// The change that brings a lost record back, unless there is a competing edit or an answer
    /// was lost on this device. A version alone does not prove that the server has the bytes in
    /// the old copy, so that copy stays.
    fn recovered(&mut self, store: &Store, lost: &Resent) -> Option<Outgoing> {
        let Resent { space, key, .. } = *lost;
        let shareable = !self.is_shared(space) || store.may_reshare(key.0, key.1, space);
        let elsewhere = space == self.account && self.is_elsewhere(space, self.account, &key);
        let held = self.spaces.get_mut(&space)?;
        let kept = held.records.get(&key);
        let keep = kept.is_some_and(|kept| !kept.removed);
        if !kept.is_some_and(|kept| kept.usable && kept.version == lost.version)
            || (keep && (!store.has(key.0, key.1) || !shareable || elsewhere))
        {
            held.copy = Copy::Preserved;
            return None;
        }
        Some(Outgoing { space, key, keep })
    }

    /// `false` when the server no longer has the bytes of the file.
    async fn send_file<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        lost: &Resent,
        file: Outgoing,
    ) -> Result<bool, Fault> {
        match self
            .send_all(api, store, &[file], Upload::Maintenance)
            .await
        {
            Ok(()) => Ok(true),
            Err(error) if error.code() == "FILE_MISSING" => {
                // A later file request can fail before the pending queue is saved.
                // Keep the confirmed result on the current queue for that retry.
                if let Some(queued) = self.resent.iter_mut().find(|queued| {
                    (queued.space, queued.key, queued.version)
                        == (lost.space, lost.key, lost.version)
                }) {
                    queued.missing = true;
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn read_earlier_files(
        &self,
        held: &mut Held,
        rows: &[SealedRecordDto],
        budget: &mut usize,
    ) {
        let snapshot = rows.last().map(|row| (row.seq, row.cached_history));
        if snapshot.is_none()
            || (held.earlier_files.snapshot.is_some() && held.earlier_files.snapshot != snapshot)
        {
            // Another tab may have replaced the retained copy. Do not mix its
            // attachment names with the ones already read from this copy.
            held.earlier_files.finished = true;
            return;
        }
        held.earlier_files.snapshot = snapshot;
        let after = held.earlier_files.after;
        let kind = RecordKind::Attachment.as_str();
        for row in rows.iter().filter(|row| row.seq > after) {
            if row.kind != kind
                || row.file_id.is_none()
                || held.records.contains_key(&(kind, row.id))
            {
                continue;
            }
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            held.earlier_files.after = row.seq;
            if let Some(file) = self.earlier_file(held, row) {
                held.earlier_files.names.push(file);
            }
        }
        held.earlier_files.finished = true;
    }

    fn earlier_file(&self, held: &Held, row: &SealedRecordDto) -> Option<(Uuid, String)> {
        let keys = held.key(self, &row.content.kid).ok()?;
        let plain = open_record(&keys, held.info.id, row).ok()?;
        let previous = Store::default();
        previous
            .load([(row.kind.as_str(), row.id, Some(plain.as_bytes()))])
            .ok()?;
        if !previous.belongs(&row.kind, row.id, held.info.id, self.account)
            || previous.content(&row.kind, row.id).ok()??.file != row.file_id
        {
            return None;
        }
        Some((row.id, previous.attachment_name(row.id)?))
    }

    pub fn missing_files(&self, store: &Store) -> Vec<Problem> {
        let kind = RecordKind::Attachment.as_str();
        let earlier = self
            .spaces
            .values()
            .filter(|held| held.info.owner.id == self.account && held.has_preserved_copy())
            .flat_map(|held| {
                held.earlier_files.names.iter().filter(move |(id, _)| {
                    !store.has(kind, *id) && !held.records.contains_key(&(kind, *id))
                })
            })
            .map(|(_, name)| name.clone());
        self.resent
            .iter()
            .filter(|lost| lost.missing)
            .filter_map(|lost| store.attachment_name(lost.key.1))
            .chain(earlier)
            .map(Problem::missing_file)
            .collect()
    }

    pub fn require_recovered(&self) -> Result<(), Fault> {
        if !self.resent.is_empty()
            || self
                .spaces
                .values()
                .any(|held| held.copy == Copy::Preserved)
        {
            return Err(Fault::rule(
                "Some records still need recovery. Keep this device’s copy before changing encryption.",
                "RECOVERY_PENDING",
            ));
        }
        Ok(())
    }

    /// Never offer the account's private recovery action for a shared space or while
    /// an interrupted replay still needs the old copy.
    pub fn private_fork(&self) -> Option<Uuid> {
        let held = self.spaces.get(&self.account)?;
        (held.copy == Copy::Preserved && !self.resent.iter().any(|lost| lost.space == self.account))
            .then_some(held.info.history)
    }

    pub fn accepted_server_copy(&mut self) {
        if let Some(held) = self.spaces.get_mut(&self.account) {
            // This session already read the current history. Rebuild a complete cache
            // from zero at the next unlock, never an incremental fragment.
            held.copy = Copy::Dropped;
        }
    }
}
