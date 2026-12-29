//! Seals and sends what this device changed.

use std::collections::HashSet;

use milestones_contracts::sealed::{
    ArchiveOperationDto, BackupTransferDto, EnvelopeDto, SaveSealedRequest, SealedChangeDto,
};
use milestones_contracts::{ErrorResponse, RoleDto};
use milestones_core::DomainResult;
use milestones_core::domains::sealed::{MAX_CHANGES, MAX_SEALED_BODY, RecordKind};
use milestones_device::Store;
use milestones_device::rows::DirectGrant;
use milestones_device::spaces::Placed;
use rsauth::vault::Envelope;
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::seal;
use crate::server::{Api, HostedProject, Server};
use crate::state::State;
use crate::sync::{Kept, RecordKey, SEALED};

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
    fn unavailable_grants() -> Fault {
        Fault::rule(
            "Your saved sharing decisions couldn’t be read. Sync again before changing access.",
            "SHARING_UNAVAILABLE",
        )
    }

    pub(crate) fn require_grants(&self) -> Result<(), Fault> {
        let held = self
            .spaces
            .get(&self.account)
            .ok_or_else(Self::unavailable_grants)?;
        if held
            .records
            .get(&(RecordKind::Inbox.as_str(), self.account))
            .is_some_and(|kept| !kept.usable)
        {
            return Err(Self::unavailable_grants());
        }
        Ok(())
    }

    /// Save just the owner's decision before changing a membership. Never move shared
    /// records while a removal still needs to change the group's key.
    pub(crate) async fn save_grant<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        space: Uuid,
        member: Uuid,
        grant: DirectGrant,
        projects: &[Uuid],
    ) -> Result<(), Fault> {
        if self
            .spaces
            .get(&space)
            .is_none_or(|held| !held.is_shared() || held.info.owner.id != self.account)
        {
            return Err(Self::unavailable_grants());
        }
        self.save_decision(api, store, |store, owner| {
            store.decide_grant(owner, space, member, grant, projects)
        })
        .await
    }

    /// Saves only the private record with the owner's decisions about sharing.
    pub(crate) async fn save_decision<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        decide: impl FnOnce(&Store, Uuid) -> DomainResult<()>,
    ) -> Result<(), Fault> {
        self.require_grants()?;
        if !store.changed().is_empty() {
            return Err(Self::unavailable_grants());
        }
        decide(store, self.account)?;
        let change = Outgoing {
            space: self.account,
            key: (RecordKind::Inbox.as_str(), self.account),
            keep: true,
        };
        self.send_all(api, store, &[change], Upload::Action).await?;
        store.confirm();
        Ok(())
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
        let publication = if api.0.hosted() {
            self.hosted_project(api, store).await?
        } else {
            None
        };
        let mut shared = self
            .spaces
            .values()
            .filter(|held| held.is_shared() && held.info.role == RoleDto::Owner)
            .peekable();
        if shared.peek().is_some() {
            let removed = shared
                .flat_map(|held| &held.records)
                .filter_map(|(key, kept)| {
                    (key.0 == RecordKind::Work.as_str() && kept.removed).then_some(key.1)
                });
            store.forget_removed_links(removed)?;
        }
        let mut outgoing = self.outgoing(store)?;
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
        publication: Option<HostedProject>,
    ) -> Result<(), Fault> {
        if publication.is_some() && (upload != Upload::Action || outgoing.is_empty()) {
            return Err(Self::unavailable_grants());
        }
        if outgoing.is_empty() {
            return Ok(());
        }
        let mut batch = SaveSealedRequest {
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
        for change in outgoing {
            let Some(mut sealed) = self.seal(store, change)? else {
                continue;
            };
            // Count the actual JSON, including IDs, tombstones and the commas between records.
            let mut length = serde_json::to_vec(&sealed)?.len();
            if upload == Upload::Maintenance
                && !batch.changes.is_empty()
                && (batch.changes.len() == MAX_CHANGES || size + 1 + length > MAX_UPLOAD)
            {
                self.send(api, batch, "changes").await?;
                // Refresh the position and byte count after the preceding batch.
                sealed.expected_seq = self.expected_position(change);
                length = serde_json::to_vec(&sealed)?.len();
                batch = SaveSealedRequest {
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
        if let Some(project) = publication {
            return api.0.publish_project(project, batch).await;
        }
        if !batch.changes.is_empty() {
            let route = upload.route(batch.changes.len(), size)?;
            self.send(api, batch, route).await?;
        }
        for held in self.spaces.values_mut() {
            for kept in held.records.values_mut() {
                kept.version = kept.version.abs();
            }
        }
        Ok(())
    }

    /// Forgets which records this device sent, so that the next pull reads them again.
    pub fn distrust_sent(&mut self) {
        for held in self.spaces.values_mut() {
            // Version zero is a recovery candidate whose first upload has not been acknowledged.
            held.records.retain(|_, kept| kept.version >= 0);
        }
    }

    fn outgoing(&self, store: &Store) -> Result<Vec<Outgoing>, Fault> {
        let shares = self
            .spaces
            .values()
            .any(|held| held.is_shared() && held.info.role == RoleDto::Owner);
        let owned_keys = self.owned_keys();
        let changed = store.changed();
        let dirty: HashSet<RecordKey> = changed.iter().map(|row| (row.kind, row.id)).collect();
        let rows: Vec<Placed> = if shares { store.placed() } else { changed };
        let mut seen: HashSet<RecordKey> = HashSet::with_capacity(rows.len());
        let mut outgoing = Vec::new();
        for row in rows {
            let key = (row.kind, row.id);
            seen.insert(key);
            let ends = |id| self.ending.contains(id);
            let homes = match row.spaces {
                Some(homes) => homes,
                // What it hangs on is gone, but the space it is in ends.
                None if self
                    .spaces
                    .iter()
                    .any(|(id, held)| ends(id) && held.live(&key).is_some()) =>
                {
                    vec![self.account]
                }
                None => continue,
            };
            let is_dirty = dirty.contains(&key);
            for (id, held) in &self.spaces {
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
                let live = held.live(&key).is_some_and(|kept| kept.usable || ends(id));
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
        for (id, held) in &self.spaces {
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

    fn expected_position(&self, change: &Outgoing) -> Option<i64> {
        let held = self.spaces.get(&change.space)?;
        let kind = change.key.0.parse::<RecordKind>().ok()?;
        (held.is_shared() && kind.requires_position(!change.keep)).then_some(held.info.seq)
    }

    fn seal(&self, store: &Store, change: &Outgoing) -> Result<Option<SealedChangeDto>, Fault> {
        let Some(held) = self.spaces.get(&change.space) else {
            return Ok(None);
        };
        let (kind, id) = change.key;
        if change.keep && held.sharing_pending {
            return Err(Fault::rule(
                "Refresh to finish updating access before sending more work to this space.",
                "SHARING_UNAVAILABLE",
            ));
        }
        if kind == RecordKind::Inbox.as_str()
            || (held.is_shared() && held.info.owner.id == self.account)
        {
            self.require_grants()?;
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
        let Envelope { kid, sealed } =
            seal(held.current(self), change.space, kind, id, version, &plain)?;
        Ok(Some(SealedChangeDto {
            space_id: change.space,
            expected_seq: self.expected_position(change),
            history: held.info.history,
            kind: kind.to_owned(),
            id,
            version,
            content: EnvelopeDto { kid, sealed },
            removed,
            file_id,
        }))
    }

    pub(super) async fn send<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        request: SaveSealedRequest,
        route: &str,
    ) -> Result<(), Fault> {
        api.send("POST", format!("{SEALED}/{route}"), &request)
            .await?;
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
        for change in request.changes {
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
                        kid: change.content.kid,
                        removed: change.removed,
                        usable: true,
                    },
                );
            }
        }
        Ok(())
    }

    pub fn renewal_pending(&self) -> bool {
        let own = self.ring.current.kid().to_string();
        self.settled.as_deref() != Some(&own)
            || self.spaces.values().any(|held| {
                held.is_shared()
                    && held.info.owner.id == self.account
                    && (held.sharing_pending
                        || held.group.as_ref().is_none_or(|group| {
                            let kid = group.keys().kid().to_string();
                            group.needs_renewal(&self.circle.identity).unwrap_or(true)
                                || held.records.values().any(|kept| kept.kid != kid)
                        }))
            })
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
            if held.sharing_pending || (held.is_shared() && held.group.is_none()) {
                continue;
            }
            let kid = held.current(self).kid().to_string();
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
            self.note_unfinished();
            tracing::warn!(code = fault.code(), "client.key.renewal_pending");
            return Ok(());
        }
        if self.spaces.contains_key(&self.account) && !self.has_unreadable() {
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
