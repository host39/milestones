//! Seals and sends what this device changed.

use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::{
    ArchiveOperationDto, BackupTransferDto, EnvelopeDto, SaveSealedRequest, SavedRecordsDto,
    SealedChangeDto, SealedRecordDto, SpaceDto, SpacePositionDto,
};
use milestones_contracts::{DetailsResponse, ErrorResponse, RoleDto, SharedKindDto};
use milestones_core::domains::sealed::{MAX_CHANGES, MAX_SEALED_BODY, RecordKind};
use milestones_device::Store;
use milestones_device::spaces::Placed;
use rsauth::vault::{Envelope, Keys, Plan};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::seal;
use crate::server::{Api, Server};
use crate::share::Publication;
use crate::state::State;
use crate::sync::apply::RecordLocations;
use crate::sync::{Copy, Held, Kept, RecordKey, SEALED};

/// A larger request takes the slower route, with the budget for a whole backup.
pub(super) const MAX_UPLOAD: usize = 8 * 1024 * 1024;

/// How changes reach the server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Upload<'a> {
    /// One edit, even when it touches several spaces or thousands of records.
    Action,
    /// An atomic write that always gets the longer deadline.
    Whole,
    /// Merge a device archive, with a restore audit record.
    Backup,
    /// A confirmed transfer rechecks the reviewed source and destination IDs at commit.
    Transfer(&'a BackupTransferDto),
    /// Only for independent repairs and key rotation. Each record is already committed.
    Maintenance,
    /// Repair a false removal without publishing into a group that just became shared.
    PrivateRepair,
}

impl Upload<'_> {
    /// Choose the route before sending any of an edit. Even a failed retry must never
    /// leave part of the edit on the server.
    pub(super) fn route(self, count: usize, bytes: usize) -> Result<&'static str, Fault> {
        if bytes > MAX_SEALED_BODY {
            return Err(Fault::rule(
                "This change exceeds 128 MiB encrypted. Nothing was saved.",
                "SEALED_CHANGE_TOO_LARGE",
            ));
        }
        Ok(
            if matches!(self, Self::Whole | Self::Backup | Self::Transfer(_))
                || count > MAX_CHANGES
                || bytes > MAX_UPLOAD
            {
                "restore"
            } else {
                "changes"
            },
        )
    }
}

/// A record to seal, or to remove from a space.
pub(super) struct Outgoing {
    pub(super) space: Uuid,
    pub(super) key: RecordKey,
    pub(super) keep: bool,
}

struct Sent {
    positions: Vec<SpacePositionDto>,
    changes: Vec<SealedChangeDto>,
}

impl Sent {
    fn next_page(
        position: &SpacePositionDto,
        held: &Held,
        changes: Vec<SealedChangeDto>,
    ) -> Option<Vec<SealedRecordDto>> {
        let count = i64::try_from(changes.len()).ok()?;
        if count == 0
            || held.again.is_some()
            || position.history != held.info.history
            || held.seq.checked_add(count)? != position.seq
            || changes
                .iter()
                .any(|change| change.history != position.history)
        {
            return None;
        }
        Some(
            changes
                .into_iter()
                .zip(held.seq + 1..=position.seq)
                .map(|(change, seq)| SealedRecordDto {
                    cached_history: Some(position.history),
                    kind: change.kind,
                    id: change.id,
                    version: change.version,
                    seq,
                    content: change.content,
                    removed: change.removed,
                    file_id: change.file_id,
                })
                .collect(),
        )
    }
}

fn blocked_reseal(fault: &Fault) -> bool {
    let Fault::Refused(reply) = fault else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<ErrorResponse>(&reply.body) else {
        return false;
    };
    matches!(
        (reply.status, body.code.as_deref(), body.field.as_deref()),
        (422, Some("FILE_MISSING"), _) | (400, Some("VALIDATION_ERROR"), Some("sealed"))
    )
}

impl State {
    pub(crate) fn sharing_unavailable() -> Fault {
        Fault::rule(
            "Refresh to finish updating access before sending more work to this space.",
            "SHARING_UNAVAILABLE",
        )
    }

    pub(crate) async fn send_sharing<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        publication: Publication,
    ) -> Result<(), Fault> {
        let batch = SaveSealedRequest {
            changes: Vec::new(),
            archive: None,
            transfer: None,
            replacement: None,
            sharing: Some(publication.rows),
        };
        let route = Upload::Action.route(0, serde_json::to_vec(&batch)?.len())?;
        self.send(api, batch, route, publication.plan)
            .await
            .map(|_| ())
    }

    /// Sends what this device changed, and moves records to the spaces they belong in.
    ///
    /// On an error the caller undoes the change and pulls: the answer may have been lost.
    pub async fn push<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        upload: Upload<'_>,
    ) -> Result<(), Fault> {
        let publication = self.placements(api, store).await?;
        self.publish(api, store, upload, publication).await
    }

    pub(crate) async fn publish<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        upload: Upload<'_>,
        publication: Option<Publication>,
    ) -> Result<(), Fault> {
        let mut previous = Vec::new();
        let mut audience_changed = false;
        let mut placing_saved_records = false;
        if let Some(publication) = &publication {
            let owner = self
                .spaces
                .get(&self.account)
                .ok_or_else(Self::sharing_unavailable)?
                .info
                .owner
                .clone();
            for placement in &publication.rows.spaces {
                let id = placement.target.id;
                let old = self.spaces.get(&id).map(|held| held.info.target);
                if let Some(held) = self.spaces.get_mut(&id) {
                    audience_changed |= held.info.target != Some(placement.target);
                    held.info.target = Some(placement.target);
                } else {
                    audience_changed |= placement.target.goal_id.is_some_and(|goal| {
                        self.groups
                            .group(&goal.to_string())
                            .is_some_and(|group| group.header().is_some())
                    });
                    let kind = match placement.target.kind {
                        SharedKindDto::Goal => RecordKind::Goal,
                        SharedKindDto::Project => RecordKind::Project,
                    };
                    placing_saved_records |= self.has_usable_private_record(kind, id);
                    self.spaces.insert(
                        id,
                        Held::new(SpaceDto {
                            id,
                            owner: owner.clone(),
                            target: Some(placement.target),
                            role: RoleDto::Owner,
                            history: placement.history,
                            previous_history: None,
                            restore_seq: 0,
                            seq: 0,
                            members: Vec::new(),
                        }),
                    );
                }
                previous.push((id, old));
            }
            self.show_spaces(store);
        }
        let result = self
            .push_staged(api, store, upload, publication, placing_saved_records)
            .await;
        if result.is_err() && !previous.is_empty() {
            for (id, old) in previous {
                if let Some(target) = old {
                    if let Some(held) = self.spaces.get_mut(&id) {
                        held.info.target = target;
                    }
                } else {
                    self.spaces.remove(&id);
                }
            }
            self.show_spaces(store);
        }
        if result.is_ok() && audience_changed {
            self.behind = true;
        }
        result
    }

    async fn push_staged<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        upload: Upload<'_>,
        publication: Option<Publication>,
        placing_saved_records: bool,
    ) -> Result<(), Fault> {
        let scan_all = self.unplaced || placing_saved_records || store.moves_others();
        let mut shared = self
            .spaces
            .values()
            .filter(|held| held.has_target() && held.info.role == RoleDto::Owner)
            .peekable();
        if scan_all && shared.peek().is_some() {
            let removed = shared
                .flat_map(|held| &held.records)
                .filter_map(|(key, kept)| {
                    (key.0 == RecordKind::Work.as_str() && kept.removed).then_some(key.1)
                });
            store.forget_removed_links(removed)?;
        }
        let mut outgoing = self.outgoing(store, scan_all)?;
        // A record that moves is added first, so that it is never missing on the server. A project
        // leaves its old space before its tasks do: without it, nobody shows the rest.
        outgoing.sort_by_key(|change| {
            (
                !change.keep,
                change.key.0 != RecordKind::WorkLinks.as_str(),
                change.key.0 != RecordKind::Project.as_str(),
            )
        });
        self.send_batch(api, store, &outgoing, upload, publication)
            .await?;
        store.confirm();
        self.unplaced = false;
        Ok(())
    }

    pub(super) async fn send_all<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        outgoing: &[Outgoing],
        upload: Upload<'_>,
    ) -> Result<(), Fault> {
        self.send_batch(api, store, outgoing, upload, None).await
    }

    async fn send_batch<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        outgoing: &[Outgoing],
        upload: Upload<'_>,
        publication: Option<Publication>,
    ) -> Result<(), Fault> {
        if outgoing.is_empty() && publication.is_none() {
            return Ok(());
        }
        let (sharing, plan) = match publication {
            Some(publication) => (Some(publication.rows), publication.plan),
            None => (None, None),
        };
        let groups_changed = plan.is_some();
        let mut keys = HashMap::new();
        for change in outgoing {
            let id = change.space;
            if let std::collections::hash_map::Entry::Vacant(entry) = keys.entry(id) {
                let key = plan
                    .as_ref()
                    .and_then(|plan| plan.group(&id.to_string()))
                    .map(|group| group.keys())
                    .or_else(|| self.spaces.get(&id).and_then(|held| self.writing(held)))
                    .ok_or_else(Self::sharing_unavailable)?;
                entry.insert(key.clone());
            }
        }
        let mut batch = SaveSealedRequest {
            sharing,
            changes: Vec::new(),
            archive: matches!(upload, Upload::Backup | Upload::Transfer(_))
                .then_some(ArchiveOperationDto::Merge),
            replacement: None,
            transfer: match upload {
                Upload::Transfer(ids) => Some(ids.clone()),
                _ => None,
            },
        };
        let empty = serde_json::to_vec(&batch)?.len();
        let mut size = empty;
        let mut sent = Vec::new();
        for change in outgoing {
            let Some(mut sealed) = self.seal(store, change, &keys[&change.space])? else {
                continue;
            };
            sealed.private_repair = upload == Upload::PrivateRepair;
            // Count the actual JSON, including IDs, tombstones and the commas between records.
            let mut length = serde_json::to_vec(&sealed)?.len();
            if matches!(upload, Upload::Maintenance | Upload::PrivateRepair)
                && !batch.changes.is_empty()
                && (batch.changes.len() == MAX_CHANGES || size + 1 + length > MAX_UPLOAD)
            {
                sent.push(self.send(api, batch, "changes", None).await?);
                // Refresh the position and byte count after the preceding batch.
                sealed.expected_seq = self.expected_position(change);
                length = serde_json::to_vec(&sealed)?.len();
                batch = SaveSealedRequest {
                    sharing: None,
                    changes: Vec::new(),
                    archive: None,
                    transfer: None,
                    replacement: None,
                };
                size = empty;
            }
            size += length + usize::from(!batch.changes.is_empty());
            upload.route(batch.changes.len() + 1, size)?;
            batch.changes.push(sealed);
        }
        if !batch.changes.is_empty() || batch.sharing.is_some() {
            let route = upload.route(batch.changes.len(), size)?;
            sent.push(self.send(api, batch, route, plan).await?);
        }
        for held in self.spaces.values_mut() {
            for kept in held.records.values_mut() {
                kept.version = kept.version.abs();
            }
        }
        self.take_sent(api, sent, groups_changed).await;
        Ok(())
    }

    async fn take_sent<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        sent: Vec<Sent>,
        groups_changed: bool,
    ) {
        let mut incomplete = HashSet::new();
        let mut saved_shared = false;
        for Sent { positions, changes } in sent {
            let mut by_space: HashMap<_, Vec<_>> = HashMap::new();
            for change in changes {
                by_space.entry(change.space_id).or_default().push(change);
            }

            let mut ids = HashSet::new();
            if positions.iter().any(|position| !ids.insert(position.id)) {
                incomplete.extend(by_space.into_keys());
                continue;
            }
            incomplete.extend(by_space.keys().filter(|id| !ids.contains(id)).copied());
            for position in positions {
                let id = position.id;
                let Some(changes) = by_space.remove(&id) else {
                    continue;
                };
                let checkpoint = self.cache_checkpoint(id);
                let Some(held) = self
                    .spaces
                    .get_mut(&id)
                    .filter(|_| !incomplete.contains(&id))
                else {
                    continue;
                };
                let Some(page) = Sent::next_page(&position, held, changes) else {
                    incomplete.insert(id);
                    continue;
                };
                let after = held.seq;
                if held.copy == Copy::Whole {
                    let inbox_removed = id == self.account
                        && page
                            .iter()
                            .any(|row| row.removed && row.kind == RecordKind::Inbox.as_str());
                    let complete = if inbox_removed {
                        false
                    } else if after == 0 {
                        api.0.kept(id).await.is_empty()
                    } else {
                        held.cache_position == Some(after)
                    };
                    if complete && api.0.keep_checkpoint(id, after, &page, checkpoint).await {
                        held.cache_position = Some(position.seq);
                        saved_shared |= held.has_target();
                    } else {
                        held.copy = Copy::Dropped;
                        held.cache_position = None;
                    }
                }
                if held.has_target() {
                    for row in &page {
                        let kind = row.kind.parse::<RecordKind>().expect("sent record kind");
                        if let Some(kept) = held.records.get_mut(&(kind.as_str(), row.id)) {
                            kept.witness =
                                Some(Box::new(crate::sync::snapshot::Witness::from(row)));
                        }
                    }
                }
                held.seq = position.seq;
            }
        }
        if saved_shared
            && !api.0.hosted()
            && let Err(fault) = self.remember_sent_snapshots(api, groups_changed).await
        {
            // A local cache failure cannot undo a confirmed server edit.
            self.behind = true;
            tracing::warn!(code = fault.code(), "client.snapshot.remember.failed");
        }
    }

    /// Forgets which records this device sent, so that the next pull reads them again.
    pub fn distrust_sent(&mut self) {
        self.unplaced = true;
        for held in self.spaces.values_mut() {
            // Version zero is a recovery candidate whose first upload has not been acknowledged.
            held.records.retain(|_, kept| kept.version >= 0);
        }
    }

    fn outgoing(&self, store: &Store, scan_all: bool) -> Result<Vec<Outgoing>, Fault> {
        let shares = self
            .spaces
            .values()
            .any(|held| held.has_target() && held.info.role == RoleDto::Owner);
        let moves_others = store.moves_others();
        let changed = store.changed();
        let dirty: HashSet<RecordKey> = changed.iter().map(|row| (row.kind, row.id)).collect();
        let all = shares && scan_all;
        let rows: Vec<Placed> = if all {
            store.placed()
        } else if shares {
            store.edited()
        } else {
            changed
        };
        let (locations, owned_keys) = if all {
            (self.record_locations(), self.owned_keys())
        } else {
            self.edited_locations(&rows)
        };
        let mut seen: HashSet<RecordKey> = HashSet::with_capacity(rows.len());
        let mut outgoing = Vec::new();
        for row in rows {
            let key = (row.kind, row.id);
            seen.insert(key);
            let existing = locations.get(&key).map_or(&[][..], Vec::as_slice);
            let homes = match row.spaces {
                Some(homes)
                    if !homes.is_empty()
                        && homes.iter().all(|home| !self.spaces.contains_key(home)) =>
                {
                    if homes.iter().any(|id| {
                        self.shut.contains_key(id)
                            || self.closed.iter().any(|problem| {
                                problem.target.is_some_and(|target| target.id == *id)
                            })
                    }) {
                        if dirty.contains(&key) {
                            return Err(Self::sharing_unavailable());
                        }
                        continue;
                    }
                    if existing.iter().any(|space| *space != self.account) {
                        if dirty.contains(&key) || moves_others {
                            return Err(Self::sharing_unavailable());
                        }
                        continue;
                    }
                    if homes
                        .iter()
                        .any(|home| store.owns_home(*home, self.account))
                    {
                        vec![self.account]
                    } else {
                        continue;
                    }
                }
                Some(homes) => homes,
                None => continue,
            };
            let is_dirty = dirty.contains(&key);
            let additional_homes = homes.iter().filter(|id| !existing.contains(id));
            for id in existing.iter().chain(additional_homes) {
                let Some(held) = self.spaces.get(id) else {
                    continue;
                };
                if held.info.owner.id != self.account && owned_keys.contains(&key) {
                    continue;
                }
                let wanted = homes.contains(id);
                // An editor's device wrote something else there. The owner's puts it right.
                let repairs =
                    key.0 == RecordKind::Progress.as_str() && held.info.owner.id == self.account;
                if !repairs && held.live(&key).is_some_and(|kept| !kept.usable) {
                    if is_dirty
                        && (wanted
                            || homes.is_empty()
                                && store.belongs(key.0, key.1, *id, held.info.owner.id))
                    {
                        return Err(Fault::rule(
                            "This device could not read the latest version. Try again after it syncs.",
                            "ENCRYPTED_RECORD_UNREADABLE",
                        ));
                    }
                    continue;
                }
                let live = held.live(&key).is_some_and(|kept| kept.usable);
                let owns = held.info.role == RoleDto::Owner;
                let differs = if wanted { is_dirty || !live } else { live };
                if (is_dirty || owns) && differs {
                    outgoing.push(Outgoing {
                        space: *id,
                        key,
                        keep: wanted,
                    });
                }
            }
        }
        // Rows that are gone, also those that another member removed from one of two spaces.
        for (id, held) in self.spaces.iter().filter(|_| scan_all) {
            let owns = shares && held.info.role == RoleDto::Owner;
            let gone = held.records.iter().filter(|(key, kept)| {
                !kept.removed
                    && kept.usable
                    && !seen.contains(*key)
                    && (owns || dirty.contains(*key))
            });
            outgoing.extend(gone.map(|(key, _)| Outgoing {
                space: *id,
                key: *key,
                keep: false,
            }));
        }
        Ok(outgoing)
    }

    fn edited_locations(&self, rows: &[Placed]) -> (RecordLocations, HashSet<RecordKey>) {
        let mut locations = RecordLocations::new();
        let mut owned = HashSet::new();
        for row in rows {
            let key = (row.kind, row.id);
            for (id, held) in &self.spaces {
                if let Some(kept) = held.records.get(&key) {
                    if !kept.removed {
                        locations.entry(key).or_default().push(*id);
                    }
                    if held.info.owner.id == self.account {
                        owned.insert(key);
                    }
                }
            }
        }
        (locations, owned)
    }

    fn expected_position(&self, change: &Outgoing) -> Option<i64> {
        let held = self.spaces.get(&change.space)?;
        let kind = change.key.0.parse::<RecordKind>().ok()?;
        (held.has_target() && kind.requires_position(!change.keep)).then_some(held.info.seq)
    }

    fn seal(
        &self,
        store: &Store,
        change: &Outgoing,
        keys: &Keys,
    ) -> Result<Option<SealedChangeDto>, Fault> {
        let Some(held) = self.spaces.get(&change.space) else {
            return Ok(None);
        };
        let (kind, id) = change.key;
        if kind == RecordKind::Inbox.as_str() && self.inbox_unreadable() {
            return Err(Self::sharing_unavailable());
        }
        let version = held
            .records
            .get(&change.key)
            .map_or(0, |kept| kept.version)
            .checked_add(1)
            .ok_or_else(|| Fault::Answer("record version too large".to_owned()))?;
        let row = change
            .keep
            .then(|| store.content(kind, id))
            .transpose()?
            .flatten();
        if change.keep && row.is_none() {
            return Err(Fault::Answer(format!("the {kind} {id} is missing")));
        }
        let file_id = row.as_ref().and_then(|row| row.file);
        let removed = row.is_none();
        let plain = match row {
            Some(row) => {
                String::from_utf8(row.bytes).map_err(|error| Fault::Answer(error.to_string()))?
            }
            None => "null".to_owned(),
        };
        let Envelope { kid, sealed } = seal(keys, change.space, kind, id, version, &plain)?;
        Ok(Some(SealedChangeDto {
            space_id: change.space,
            expected_seq: self.expected_position(change),
            private_repair: false,
            history: held.info.history,
            kind: kind.to_owned(),
            id,
            version,
            content: EnvelopeDto { kid, sealed },
            removed,
            file_id,
        }))
    }

    async fn send<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        request: SaveSealedRequest,
        route: &str,
        plan: Option<Box<Plan>>,
    ) -> Result<Sent, Fault> {
        let reply = api
            .send("POST", format!("{SEALED}/{route}"), &request)
            .await?;
        let answer: DetailsResponse<SavedRecordsDto> = serde_json::from_slice(&reply.body)?;
        if let Some(plan) = plan {
            self.accept_group_receipt(*plan, answer.data.groups, request.sharing.as_ref())?;
        }
        if !self.resent.is_empty() {
            // A person may remove a missing attachment. Acknowledge that choice only once
            // the tombstone has committed, never on a refused write or a lost response.
            let removed: HashSet<_> = request
                .changes
                .iter()
                .filter(|change| change.kind == RecordKind::Attachment.as_str() && change.removed)
                .map(|change| (change.space_id, change.id))
                .collect();
            self.resent.retain(|lost| {
                lost.key.0 != RecordKind::Attachment.as_str()
                    || !removed.contains(&(lost.space, lost.key.1))
            });
        }
        for change in &request.changes {
            let Ok(kind) = change.kind.parse::<RecordKind>() else {
                continue;
            };
            if let Some(held) = self.spaces.get_mut(&change.space_id) {
                // Account for earlier batches of this operation without advancing
                // the read cursor past records missing from the local cache.
                held.info.seq = held.info.seq.saturating_add(1);
                held.records.insert(
                    (kind.as_str(), change.id),
                    Kept {
                        // Maintenance can span requests. See `distrust_sent`.
                        version: -change.version,
                        kid: change.content.kid.clone(),
                        removed: change.removed,
                        usable: true,
                        witness: None,
                    },
                );
            }
        }
        Ok(Sent {
            positions: answer.data.spaces,
            changes: request.changes,
        })
    }

    pub fn renewal_pending(&self) -> bool {
        let own = self.ring.current.kid().to_string();
        self.settled.as_deref() != Some(&own)
            || self.spaces.values().any(|held| {
                held.has_target()
                    && held.info.owner.id == self.account
                    && self.writing(held).is_none_or(|keys| {
                        let kid = keys.kid().to_string();
                        held.records.values().any(|kept| kept.kid != kid)
                    })
            })
            || self
                .closed
                .iter()
                .any(|problem| problem.account == Some(self.account))
            || !matches!(self.groups.chores(self.caller(),&self.circle.trust), Ok(chores) if chores.is_empty())
    }

    /// Seals owned records again after the account or a managed group changes keys.
    pub async fn reseal<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        // A missing file may still depend on a previous key. Never retire it during recovery.
        if self.require_recovered().is_err() {
            return Ok(());
        }
        let current = self.ring.current.kid().to_string();
        let mut old = Vec::new();
        for held in self
            .spaces
            .values()
            .filter(|held| held.info.owner.id == self.account)
        {
            let Some(keys) = self.writing(held) else {
                continue;
            };
            let kid = keys.kid().to_string();
            old.extend(
                held.records
                    .iter()
                    .filter(|(_, kept)| kept.usable && kept.kid != kid)
                    .map(|(key, kept)| Outgoing {
                        space: held.info.id,
                        key: *key,
                        keep: !kept.removed,
                    }),
            );
        }
        if let Err(fault) = self.send_all(api, store, &old, Upload::Maintenance).await {
            if !blocked_reseal(&fault) {
                return Err(fault);
            }
            // Records and older keys stay available for repair. Pull acknowledged batches again
            // on the next sync rather than treating a partial rotation as complete.
            self.distrust(&fault);
            self.reseal_blocked = true;
            tracing::warn!(code = fault.code(), "client.key.renewal_pending");
            return Ok(());
        }
        self.reseal_blocked = false;
        if self.spaces.contains_key(&self.account)
            && !self.has_unreadable()
            && self.record_snapshots.values().all(|saved| {
                saved
                    .sealed
                    .split_once('.')
                    .is_some_and(|(kid, _)| kid == current)
            })
        {
            self.ring.retire();
            self.settled = Some(current);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Reply;

    #[test]
    fn receipts_require_a_contiguous_position_in_the_same_history() {
        use milestones_contracts::sealed::PersonDto;

        let id = Uuid::from_u128(1);
        let history = Uuid::from_u128(2);
        let mut held = Held::new(SpaceDto {
            id,
            owner: PersonDto {
                id,
                name: String::new(),
                username: None,
            },
            target: None,
            role: RoleDto::Owner,
            seq: 6,
            history,
            previous_history: None,
            restore_seq: 0,
            members: Vec::new(),
        });
        held.seq = 6;
        let change = |version| SealedChangeDto {
            space_id: id,
            expected_seq: None,
            private_repair: false,
            history,
            kind: "goal".to_owned(),
            id: Uuid::now_v7(),
            version,
            content: EnvelopeDto {
                kid: "key".to_owned(),
                sealed: "sealed".to_owned(),
            },
            removed: version == 2,
            file_id: None,
        };
        let mut receipt = SpacePositionDto {
            id,
            history,
            seq: 8,
        };
        let page =
            Sent::next_page(&receipt, &held, vec![change(1), change(2)]).expect("contiguous");
        assert_eq!(page.iter().map(|row| row.seq).collect::<Vec<_>>(), [7, 8]);
        assert_eq!(page[1].cached_history, Some(history));
        assert!(page[1].removed);

        assert!(Sent::next_page(&receipt, &held, vec![]).is_none());
        for position in [0, 6, 9, i64::MAX] {
            receipt.seq = position;
            assert!(Sent::next_page(&receipt, &held, vec![change(1), change(2)]).is_none());
        }
        receipt.seq = 8;
        receipt.history = Uuid::nil();
        assert!(Sent::next_page(&receipt, &held, vec![change(1), change(2)]).is_none());
        receipt.history = history;
        held.again = Some(HashSet::new());
        assert!(Sent::next_page(&receipt, &held, vec![change(1), change(2)]).is_none());

        held.again = None;
        held.seq = i64::MAX - 1;
        receipt.seq = i64::MAX;
        let page = Sent::next_page(&receipt, &held, vec![change(1)]).expect("last position");
        assert_eq!(page[0].seq, i64::MAX);
    }

    #[test]
    fn an_edit_looks_at_its_own_rows() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        use std::time::{Duration, Instant};

        use milestones_contracts::SharedKindDto;
        use milestones_contracts::sealed::{PersonDto, SpaceTargetDto};
        use milestones_core::{Edit, Goal, GoalRepository, Presentation, Record};
        use rsauth::vault::Memory;

        use crate::keys::{Circle, Ring};

        let account = Uuid::from_u128(1);
        let at = jiff::Timestamp::UNIX_EPOCH;
        let store = Store::default();
        let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
        let circle = Circle::new(&account.to_string()).expect("ring identity");
        let mut state = State::new(account, ring, Memory::new(), circle);
        let mut goals = Vec::new();
        let mut space = Held::new(SpaceDto {
            id: account,
            owner: PersonDto {
                id: account,
                name: String::new(),
                username: None,
            },
            target: None,
            role: RoleDto::Owner,
            seq: 0,
            history: Uuid::nil(),
            previous_history: None,
            restore_seq: 0,
            members: Vec::new(),
        });
        let kept = || Kept {
            version: 1,
            kid: "key".into(),
            removed: false,
            usable: true,
            witness: None,
        };
        for _ in 0..400 {
            let goal =
                Goal::new(Record::new(account, None, at).expect("record"), "Shared").expect("goal");
            let mut held = Held::new(space.info.clone());
            held.info.id = goal.id();
            held.info.target = Some(SpaceTargetDto {
                kind: SharedKindDto::Goal,
                id: goal.id(),
                goal_id: None,
            });
            held.records.insert(("goal", goal.id()), kept());
            state.spaces.insert(held.info.id, held);
            goals.push(goal);
        }
        for _ in 0..19_600 {
            let goal = Goal::new(Record::new(account, None, at).expect("record"), "Private")
                .expect("goal");
            space.records.insert(("goal", goal.id()), kept());
            goals.push(goal);
        }
        state.spaces.insert(account, space);
        state.show_spaces(&store);
        for goal in &goals {
            let bytes = serde_json::to_vec(goal).expect("JSON");
            store
                .load([("goal", goal.id(), Some(bytes.as_slice()))])
                .expect("store goal");
        }

        assert!(
            state
                .outgoing(&store, state.unplaced)
                .expect("settled rows")
                .is_empty()
        );
        state.unplaced = false;

        let goal = goals.first_mut().expect("goal to edit");
        let edit = Edit {
            id: goal.id(),
            owner: account,
            actor: account,
            expected_revision: goal.record().revision(),
            at,
        };
        goal.update(edit, "Renamed", Presentation::default(), 0)
            .expect("rename");
        let mut save = std::pin::pin!(GoalRepository::save(&store, edit, goal));
        assert!(matches!(
            save.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(()))
        ));
        assert!(!store.moves_others());

        let start = Instant::now();
        let outgoing = state
            .outgoing(&store, state.unplaced || store.moves_others())
            .expect("outgoing edit");
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(
            outgoing
                .iter()
                .all(|row| row.keep && row.space == goal.id())
        );
        let mut keys: Vec<_> = outgoing.iter().map(|row| row.key.0).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["activity", "goal"]);
        assert!(outgoing.iter().any(|row| row.key == ("goal", goal.id())));
    }

    #[test]
    fn a_failed_second_request_leaves_the_first_batch_to_be_read() {
        use std::cell::Cell;
        use std::future::Future;
        use std::task::{Context, Poll, Waker};

        use milestones_contracts::sealed::PersonDto;
        use milestones_core::{Goal, Record};
        use rsauth::vault::Memory;

        use crate::keys::{Circle, Ring};
        use crate::server::{Call, Payload};

        struct Interrupted {
            history: Uuid,
            writes: Cell<usize>,
            cache_writes: Cell<usize>,
        }

        #[async_trait::async_trait(?Send)]
        impl Server for Interrupted {
            async fn send(&self, call: Call) -> Option<Reply> {
                assert_eq!(call.path, format!("{SEALED}/changes"));
                let Payload::Json(body) = call.payload else {
                    panic!("expected a sealed batch");
                };
                let batch: SaveSealedRequest = serde_json::from_str(&body).expect("request");
                let count = self.writes.get();
                self.writes.set(count + 1);
                if count == 1 {
                    assert_eq!(batch.changes.len(), 1);
                    return None;
                }
                assert_eq!(batch.changes.len(), MAX_CHANGES);
                Some(Reply::json(
                    200,
                    &serde_json::json!({
                        "data": {"spaces": [{
                            "id": batch.changes[0].space_id,
                            "history": self.history,
                            "seq": MAX_CHANGES
                        }]}
                    }),
                ))
            }

            async fn keep(&self, _: Uuid, _: i64, _: &[SealedRecordDto]) -> bool {
                self.cache_writes.set(self.cache_writes.get() + 1);
                true
            }
        }

        let account = Uuid::from_u128(1);
        let history = Uuid::from_u128(2);
        let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
        let circle = Circle::new(&account.to_string()).expect("identity");
        let mut state = State::new(account, ring, Memory::new(), circle);
        state.spaces.insert(
            account,
            Held::new(SpaceDto {
                id: account,
                owner: PersonDto {
                    id: account,
                    name: String::new(),
                    username: None,
                },
                target: None,
                role: RoleDto::Owner,
                seq: 0,
                history,
                previous_history: None,
                restore_seq: 0,
                members: Vec::new(),
            }),
        );
        let store = Store::default();
        let mut outgoing = Vec::new();
        for _ in 0..=MAX_CHANGES {
            let goal = Goal::new(
                Record::new(account, None, jiff::Timestamp::UNIX_EPOCH).expect("record"),
                "Goal",
            )
            .expect("goal");
            let bytes = serde_json::to_vec(&goal).expect("JSON");
            store
                .load([("goal", goal.id(), Some(bytes.as_slice()))])
                .expect("load");
            outgoing.push(Outgoing {
                space: account,
                key: ("goal", goal.id()),
                keep: true,
            });
        }
        let server = Interrupted {
            history,
            writes: Cell::new(0),
            cache_writes: Cell::new(0),
        };
        let api = Api(&server);
        {
            let mut send =
                std::pin::pin!(state.send_all(&api, &store, &outgoing, Upload::Maintenance));
            assert!(matches!(
                send.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(Err(Fault::Offline))
            ));
        }
        assert_eq!(server.writes.get(), 2);
        assert_eq!(server.cache_writes.get(), 0);
        assert_eq!(state.spaces[&account].seq, 0);
        state.distrust_sent();
        assert!(state.spaces[&account].records.is_empty());
    }

    #[test]
    fn reseal_defers_only_definitive_record_refusals() {
        for (status, code, field, deferred) in [
            (422, "FILE_MISSING", None, true),
            (400, "VALIDATION_ERROR", Some("sealed"), true),
            (400, "VALIDATION_ERROR", Some("kid"), false),
            (401, "UNAUTHORIZED", None, false),
            (403, "FORBIDDEN", None, false),
            (409, "SEALED_HISTORY_CHANGED", None, false),
            (409, "ENCRYPTION_ROLLBACK", None, false),
            (503, "TEMPORARILY_UNAVAILABLE", None, false),
        ] {
            let reply = Reply::json(
                status,
                &serde_json::json!({"error":"test refusal", "code":code, "field":field}),
            );
            assert_eq!(blocked_reseal(&Fault::Refused(reply)), deferred, "{code}");
        }
        assert!(!blocked_reseal(&Fault::Offline));
    }
}
