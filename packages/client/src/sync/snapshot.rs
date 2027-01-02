use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use milestones_contracts::SharedKindDto;
use milestones_contracts::sealed::{
    ReadRecordsRequest, RecordPositionDto, SealedRecordDto, SpaceRecordsDto, SpaceTargetDto,
};
use rsauth::vault::{Envelope, KeyRing, RecordSnapshot, SnapshotRecord, SnapshotScope, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Seen, SpaceSnapshot};
use crate::random;
use crate::server::{Api, Server};
use crate::state::State;
use crate::sync::read::{incomplete_records, open_record};
use crate::sync::{Copy, Held, SEALED};

pub(crate) type EarlierRings = OnceCell<Vec<KeyRing>>;

// Android limits the complete observation to 16 MiB, including the sealed ring and vault memory.
const SNAPSHOT_BUDGET: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct Witness {
    seq: i64,
    row_version: i64,
    removed: bool,
    file_id: Option<Uuid>,
    id: String,
    version: String,
    envelope: Envelope,
}

impl Witness {
    // The feed boundary covers positions, including tombstones and attachment references.
    fn version(record: &SealedRecordDto) -> String {
        format!(
            "{}/{}/{}/{}",
            record.seq,
            record.version,
            record.removed,
            record
                .file_id
                .map(|file| file.to_string())
                .unwrap_or_default()
        )
    }

    pub(super) fn matches(&self, record: &SealedRecordDto) -> bool {
        self.version == Self::version(record)
            && self.envelope.kid == record.content.kid
            && self.envelope.sealed == record.content.sealed
    }

    pub(super) fn row(&self, key: super::RecordKey, history: Uuid) -> SealedRecordDto {
        SealedRecordDto {
            cached_history: Some(history),
            kind: key.0.to_owned(),
            id: key.1,
            version: self.row_version,
            seq: self.seq,
            content: milestones_contracts::sealed::EnvelopeDto {
                kid: self.envelope.kid.clone(),
                sealed: self.envelope.sealed.clone(),
            },
            removed: self.removed,
            file_id: self.file_id,
        }
    }

    fn entry<'a>(&'a self, group: &'a str, kind: &'a str) -> SnapshotRecord<'a> {
        SnapshotRecord {
            group,
            kind,
            id: &self.id,
            version: &self.version,
            envelope: &self.envelope,
        }
    }
}

impl From<&SealedRecordDto> for Witness {
    fn from(record: &SealedRecordDto) -> Self {
        Self {
            seq: record.seq,
            row_version: record.version,
            removed: record.removed,
            file_id: record.file_id,
            id: record.id.to_string(),
            version: Self::version(record),
            envelope: Envelope {
                kid: record.content.kid.clone(),
                sealed: record.content.sealed.clone(),
            },
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum CacheRead {
    Unobserved,
    Verified,
    Repaired,
}

fn boundary(seq: i64, goal_id: Option<Uuid>, owned_kind: Option<SharedKindDto>) -> String {
    let base = format!(
        "{seq}/{}",
        goal_id.map(|id| id.to_string()).unwrap_or_default()
    );
    match owned_kind {
        Some(SharedKindDto::Goal) => format!("{base}/owned-goal"),
        Some(SharedKindDto::Project) => format!("{base}/owned-project"),
        None => base,
    }
}

impl SpaceSnapshot {
    fn storage_bytes(&self) -> usize {
        self.sealed.len() + 192
    }
}

impl State {
    pub(super) fn cache_checkpoint(&self, id: Uuid) -> Option<(Uuid, i64)> {
        self.record_snapshots
            .get(&id)
            .map(|saved| (saved.history, saved.seq))
    }

    fn open_snapshot(&self, id: Uuid, saved: &SpaceSnapshot) -> Result<RecordSnapshot, VaultError> {
        self.open_snapshot_in(&self.groups, id, saved)
    }

    fn open_snapshot_in(
        &self,
        ring: &KeyRing,
        id: Uuid,
        saved: &SpaceSnapshot,
    ) -> Result<RecordSnapshot, VaultError> {
        let (kid, _) = saved.sealed.split_once('.').ok_or(VaultError::Restored)?;
        ring.open_record_snapshot(
            self.ring.key(kid)?,
            SnapshotScope {
                account: &self.account.to_string(),
                group: &id.to_string(),
                feed: &saved.history.to_string(),
                boundary: &boundary(saved.seq, saved.goal_id, saved.owned_kind),
            },
            Some(&saved.sealed),
        )
    }

    pub(super) fn keep_earlier_group_ring(&mut self) {
        let Some(sealed) = self.sealed_groups.as_ref() else {
            return;
        };
        if !self.record_snapshots.is_empty() {
            crate::keys::retain_earlier_ring(&mut self.earlier_group_rings, sealed);
        }
    }

    fn with_owned_snapshot<T>(
        &self,
        id: Uuid,
        saved: &SpaceSnapshot,
        earlier: &EarlierRings,
        read: impl Fn(&KeyRing, RecordSnapshot) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        let account = self.account.to_string();
        let group = id.to_string();
        let open = |ring: &KeyRing| {
            if !ring.manages(&account, &group) {
                return Err(VaultError::Restored);
            }
            read(ring, self.open_snapshot_in(ring, id, saved)?)
        };
        if let Ok(result) = open(&self.groups) {
            return Ok(result);
        }
        // A restore may leave hundreds of copies under the same earlier ring.
        let rings = earlier.get_or_init(|| {
            self.earlier_group_rings
                .iter()
                .chain(self.sealed_groups.iter())
                .rev()
                .filter_map(|sealed| self.ring.checked_groups(self.account, sealed).ok())
                .collect()
        });
        rings
            .iter()
            .find_map(|ring| open(ring).ok())
            .ok_or(VaultError::Restored)
    }

    pub(crate) fn owned_snapshot_target(
        &self,
        id: Uuid,
        earlier: &EarlierRings,
    ) -> Option<SpaceTargetDto> {
        let saved = self.record_snapshots.get(&id)?;
        let kind = saved.owned_kind?;
        self.with_owned_snapshot(id, saved, earlier, |_, _| Ok(()))
            .ok()?;
        Some(SpaceTargetDto {
            id,
            kind,
            goal_id: saved.goal_id,
        })
    }

    /// Open a complete owned copy from local storage for export only.
    pub(crate) fn open_earlier_group_copy(
        &self,
        id: Uuid,
        rows: &[SealedRecordDto],
        earlier: &EarlierRings,
    ) -> Result<Vec<String>, VaultError> {
        let saved = self.recovery_snapshot(id).ok_or(VaultError::Restored)?;
        self.open_owned_copy(id, rows, saved, earlier)
    }

    /// The active cache may have advanced while this tab kept its earlier observation.
    pub(crate) fn open_newer_local_copy(
        &self,
        id: Uuid,
        rows: &[SealedRecordDto],
        saved: &Seen,
        rings: &EarlierRings,
    ) -> Result<Vec<String>, VaultError> {
        let prior = self.recovery_snapshot(id).ok_or(VaultError::Restored)?;
        let added = saved
            .record_snapshots
            .get(&id)
            .filter(|next| {
                next.seq > prior.seq
                    && next.history == prior.history
                    && next.owned_kind == prior.owned_kind
                    && next.goal_id == prior.goal_id
            })
            .ok_or(VaultError::Restored)?;
        rings.get_or_init(|| {
            saved
                .earlier_group_rings
                .iter()
                .chain(saved.sealed_groups.iter())
                .rev()
                .filter_map(|sealed| self.ring.checked_groups(self.account, sealed).ok())
                .collect()
        });
        self.open_owned_copy(id, rows, added, rings)
    }

    fn recovery_snapshot(&self, id: Uuid) -> Option<&SpaceSnapshot> {
        let active = self
            .spaces
            .get(&id)
            .or_else(|| self.deferred.get(&id))
            .is_some_and(|held| held.info.owner.id == self.account && held.has_preserved_copy());
        self.record_snapshots
            .get(&id)
            .filter(|saved| active || self.lost_copies.contains(&id) && saved.owned_kind.is_some())
    }

    fn open_owned_copy(
        &self,
        id: Uuid,
        rows: &[SealedRecordDto],
        saved: &SpaceSnapshot,
        earlier: &EarlierRings,
    ) -> Result<Vec<String>, VaultError> {
        if rows.windows(2).any(|p| p[0].seq >= p[1].seq)
            || rows.last().is_none_or(|row| row.seq != saved.seq)
            || rows
                .iter()
                .any(|row| row.cached_history != Some(saved.history))
        {
            return Err(VaultError::Restored);
        }
        let group = id.to_string();
        self.with_owned_snapshot(id, saved, earlier, |ring, snapshot| {
            let mut proof = snapshot.repair(ring)?;
            if !rows
                .iter()
                .all(|row| proof.retain(Witness::from(row).entry(&group, &row.kind)))
                || !proof.finish()?
            {
                return Err(VaultError::Restored);
            }
            let held = ring.group(&group).ok_or(VaultError::Restored)?;
            rows.iter()
                .map(|row| open_record(&held.key(&row.content.kid)?, id, row))
                .collect()
        })
    }

    pub(super) fn update_snapshots(
        &self,
        snapshots: &mut HashMap<Uuid, SpaceSnapshot>,
    ) -> Result<(), VaultError> {
        snapshots.retain(|id, _| {
            self.spaces.contains_key(id)
                || self.deferred.contains_key(id)
                || self.lost_copies.contains(id)
        });
        let account = self.account.to_string();
        let current = &self.ring.current;
        let kid = current.kid().to_string();
        for (&id, saved) in snapshots.iter_mut() {
            if saved
                .sealed
                .split_once('.')
                .is_some_and(|(old, _)| old == kid)
            {
                continue;
            }
            if let Ok(snapshot) = self.open_snapshot(id, saved) {
                saved.sealed = snapshot.seal(&mut random, current)?;
            }
        }
        let mut used: usize = snapshots.values().map(SpaceSnapshot::storage_bytes).sum();
        for held in self.spaces.values().filter(|held| held.has_target()) {
            let id = held.info.id;
            let history = held.info.history;
            if self.lost_copies.contains(&id) {
                continue;
            }
            let goal_id = held.info.target.and_then(|target| target.goal_id);
            let owned_kind = (held.info.owner.id == self.account)
                .then(|| held.info.target.map(|target| target.kind))
                .flatten();
            let prior = snapshots.get(&id).filter(|saved| saved.history == history);
            if prior.is_some_and(|saved| {
                saved.seq == held.seq
                    && saved.goal_id == goal_id
                    && saved.owned_kind == owned_kind
                    && saved
                        .sealed
                        .split_once('.')
                        .is_some_and(|(old, _)| old == kid)
            }) {
                continue;
            }
            if held.copy != Copy::Whole || held.cache_position != Some(held.seq) {
                continue;
            }
            let previous = prior.and_then(|saved| self.open_snapshot(id, saved).ok());
            let last = held
                .records
                .values()
                .filter_map(|row| row.witness.as_ref().map(|w| w.seq))
                .max();
            if last != Some(held.seq) {
                continue;
            }
            let group = id.to_string();
            let records: Option<Vec<_>> = held
                .records
                .iter()
                .map(|(key, kept)| {
                    kept.witness
                        .as_deref()
                        .filter(|_| kept.usable)
                        .map(|w| w.entry(&group, key.0))
                })
                .collect();
            let Some(records) = records else {
                continue;
            };
            let Ok(snapshot) = self.groups.record_snapshot(
                SnapshotScope {
                    account: &account,
                    group: &group,
                    feed: &history.to_string(),
                    boundary: &boundary(held.seq, goal_id, owned_kind),
                },
                previous.as_ref(),
                records,
            ) else {
                continue;
            };
            let Ok(sealed) = snapshot.seal(&mut random, current) else {
                continue;
            };
            let next = SpaceSnapshot {
                history,
                seq: held.seq,
                goal_id,
                owned_kind,
                sealed,
            };
            let without_previous =
                used - snapshots.get(&id).map_or(0, SpaceSnapshot::storage_bytes);
            if without_previous + next.storage_bytes() <= SNAPSHOT_BUDGET {
                used = without_previous + next.storage_bytes();
                snapshots.insert(id, next);
            }
        }
        Ok(())
    }

    pub(super) async fn remember_sent_snapshots<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        groups_changed: bool,
    ) -> Result<(), Fault> {
        let mut seen = self.seen();
        self.update_snapshots(&mut seen.record_snapshots)?;
        if seen.record_snapshots != self.record_snapshots {
            if groups_changed {
                seen.sealed_groups = Some(self.groups.seal(
                    &mut crate::random,
                    &self.ring.current,
                    &self.account.to_string(),
                )?);
            }
            api.0.remember(&seen).await?;
            self.sealed_groups = seen.sealed_groups;
            self.record_snapshots = seen.record_snapshots;
        }
        Ok(())
    }

    pub(super) async fn repair_kept<S: Server>(
        &self,
        api: &Api<'_, S>,
        held: &Held,
        kept: &mut Vec<SealedRecordDto>,
    ) -> Result<CacheRead, Fault> {
        let id = held.info.id;
        let Some(saved) = self.record_snapshots.get(&id).filter(|saved| {
            held.has_target() && held.info.history == saved.history && held.info.seq >= saved.seq
        }) else {
            return Ok(CacheRead::Unobserved);
        };
        let group = id.to_string();
        let snapshot = self.open_snapshot(id, saved)?;
        let mut repair = snapshot.repair(&self.groups)?;
        let mut retained = HashSet::new();
        let mut repaired = Vec::new();
        for (index, row) in kept.iter().enumerate() {
            if row.cached_history == Some(saved.history)
                && row.seq <= saved.seq
                && repair.retain(Witness::from(row).entry(&group, &row.kind))
                && retained.insert((&row.kind, row.id))
            {
                repaired.push(index);
            }
        }
        if repair.missing().next().is_none() && repaired.len() == kept.len() {
            return Ok(CacheRead::Verified);
        }
        let mut verified: Vec<_> = repaired
            .into_iter()
            .map(|index| kept[index].clone())
            .collect();
        let mut after = 0;
        if repair.missing().next().is_some() {
            let earlier = api.0.kept_checkpoint(id, saved.history, saved.seq).await;
            let mut known: HashSet<_> = verified
                .iter()
                .map(|row| (row.kind.clone(), row.id))
                .collect();
            for row in earlier {
                if row.cached_history == Some(saved.history)
                    && row.seq <= saved.seq
                    && !known.contains(&(row.kind.clone(), row.id))
                    && repair.retain(Witness::from(&row).entry(&group, &row.kind))
                {
                    known.insert((row.kind.clone(), row.id));
                    verified.push(row);
                }
            }
        }
        let mut missing: HashSet<_> = repair
            .missing()
            .map(|(kind, id)| (kind.to_owned(), id.to_owned()))
            .collect();
        while after < saved.seq && !missing.is_empty() {
            let mut pages: Vec<SpaceRecordsDto> = api
                .post_list(
                    format!("{SEALED}/records"),
                    &ReadRecordsRequest {
                        spaces: vec![RecordPositionDto { id, after }],
                    },
                )
                .await?;
            let [page] = pages.as_mut_slice() else {
                return Err(incomplete_records());
            };
            if page.space_id != id || page.records.is_empty() {
                return Err(incomplete_records());
            }
            for mut row in page.records.drain(..) {
                if row.seq <= after {
                    return Err(incomplete_records());
                }
                after = row.seq;
                if after > saved.seq {
                    break;
                }
                let record_id = row.id.to_string();
                if !missing.remove(&(row.kind.clone(), record_id)) {
                    continue;
                }
                let witness = Witness::from(&row);
                let key = repair.accept(witness.entry(&group, &row.kind))?;
                open_record(&key, id, &row)?;
                row.cached_history = Some(saved.history);
                verified.push(row);
            }
        }
        if !repair.finish()? {
            return Err(incomplete_records());
        }
        verified.sort_unstable_by_key(|row| row.seq);
        if verified.last().map_or(0, |row| row.seq) != saved.seq {
            return Err(incomplete_records());
        }
        *kept = verified;
        Ok(CacheRead::Repaired)
    }
}
