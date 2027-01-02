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
use crate::sync::{Copy, EarlierRings, FILES_PER_SYNC, Held, Resent};

impl State {
    /// Sends what the server lost, for example because it was restored from a backup.
    pub async fn send_again<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        let mut outgoing = Vec::new();
        let mut repairs = Vec::new();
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
            if change.keep && lost.key.0 == RecordKind::Attachment.as_str() {
                if !lost.missing && files.len() < FILES_PER_SYNC {
                    files.push((lost, change));
                } else {
                    pending.push(lost);
                }
            } else if lost.private_repair {
                repairs.push(change);
            } else {
                outgoing.push(change);
            }
        }
        self.send_all(api, store, &outgoing, Upload::Maintenance)
            .await?;
        self.send_all(api, store, &repairs, Upload::PrivateRepair)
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
        let shareable = !self.has_target(space) || store.may_reshare(key.0, key.1, space);
        let elsewhere = space == self.account && self.is_elsewhere(space, self.account, &key);
        let now_shared = lost.private_repair && self.has_people(space);
        let held = self.spaces.get_mut(&space)?;
        if now_shared {
            held.copy = Copy::Preserved;
            self.went_back = true;
            return None;
        }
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
        let upload = if lost.private_repair {
            Upload::PrivateRepair
        } else {
            Upload::Maintenance
        };
        match self.send_all(api, store, &[file], upload).await {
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

    pub(super) fn preserve_missing(&mut self, current: &HashSet<Uuid>) {
        let earlier = EarlierRings::new();
        let missing: Vec<_> = self
            .record_snapshots
            .keys()
            .copied()
            .filter(|id| !current.contains(id) && !self.lost_copies.contains(id))
            .filter(|id| self.owned_snapshot_target(*id, &earlier).is_some())
            .collect();
        if !self.restore_pull {
            self.check_gone.extend(missing.iter().copied());
        }
        self.lost_copies.extend(missing);
    }

    pub(super) async fn forget_observed_deletions<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) {
        let gone = std::mem::take(&mut self.check_gone);
        if self.restore_pull {
            return;
        }
        let earlier = EarlierRings::new();
        for &id in &gone {
            let Some(target) = self.owned_snapshot_target(id, &earlier) else {
                continue;
            };
            let kind = match target.kind {
                milestones_contracts::SharedKindDto::Goal => RecordKind::Goal,
                milestones_contracts::SharedKindDto::Project => RecordKind::Project,
            };
            if self.has_usable_private_record(kind, target.id)
                && (store.is_deleted(self.account, super::shared(target))
                    || store.belongs(kind.as_str(), target.id, self.account, self.account))
            {
                api.0.drop_kept(id).await;
                self.lost_copies.remove(&id);
                self.record_snapshots.remove(&id);
            }
        }
        if gone.iter().any(|id| self.lost_copies.contains(id)) {
            self.keep_earlier_group_ring();
        }
    }

    pub(super) fn may_rewind_private_copy(&self, private: bool) -> bool {
        private && self.lost_copies.is_empty()
    }

    pub fn require_recovered(&self) -> Result<(), Fault> {
        if !self.resent.is_empty()
            || !self.lost_copies.is_empty()
            || self
                .spaces
                .values()
                .chain(self.deferred.values())
                .any(|held| held.info.owner.id == self.account && held.has_preserved_copy())
        {
            return Err(Fault::rule(
                "Some records still need recovery. Keep this device’s copy before changing encryption.",
                "RECOVERY_PENDING",
            ));
        }
        Ok(())
    }

    pub(crate) fn earlier_copies(&self) -> Vec<(Uuid, Uuid)> {
        let mut copies: Vec<_> = self
            .spaces
            .values()
            .chain(self.deferred.values())
            .filter(|held| held.info.owner.id == self.account && held.has_preserved_copy())
            .map(|held| (held.info.id, held.info.history))
            .collect();
        copies.extend(
            self.lost_copies
                .iter()
                .filter(|id| !self.spaces.contains_key(id) && !self.deferred.contains_key(id))
                .map(|id| (*id, Uuid::nil())),
        );
        copies.sort_unstable_by_key(|(id, _)| *id);
        if self.resent.iter().any(|row| {
            copies
                .binary_search_by_key(&row.space, |(id, _)| *id)
                .is_ok()
        }) {
            copies.clear();
        }
        copies
    }

    pub(crate) fn archive_context(
        &self,
        excluded: &HashSet<Uuid>,
    ) -> impl Iterator<Item = (Uuid, super::RecordKey)> {
        self.spaces
            .values()
            .filter(|held| held.info.owner.id == self.account && !excluded.contains(&held.info.id))
            .flat_map(|held| {
                held.records.iter().filter_map(|(key, row)| {
                    (row.usable && !row.removed).then_some((held.info.id, *key))
                })
            })
    }

    pub(crate) fn accepted_server_copy(&mut self, spaces: &[Uuid]) {
        for id in spaces {
            if let Some(held) = self
                .spaces
                .get_mut(id)
                .or_else(|| self.deferred.get_mut(id))
            {
                // Rebuild the complete cache from zero on the next unlock.
                held.copy = Copy::Dropped;
            }
            self.record_snapshots.remove(id);
            self.lost_copies.remove(id);
        }
    }
}
