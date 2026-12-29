//! Reads and opens the sealed records of a space.

use milestones_contracts::sealed::{SealedRecordDto, SpaceDto};
use milestones_core::domains::sealed::RecordKind;
use rsauth::vault::{Envelope, Keys, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::open;
use crate::problem::Problem;
use crate::server::{Api, Reply, Server};
use crate::state::State;
use crate::sync::{Copy, Held, Kept, Opened, PAGE, RecordKey, Resent, SEALED};

/// A position before the backup belongs to both histories. A position after the backup
/// can only use the normal rewind when no device has written on the new history yet.
fn diverged(info: &SpaceDto, previous: Uuid, seq: i64, private: bool) -> bool {
    if previous == info.history {
        return false;
    }
    if Some(previous) != info.previous_history {
        return true;
    }
    seq > info.restore_seq && (!private || info.seq > info.restore_seq)
}

pub(crate) fn open_record(
    keys: &Keys,
    space: Uuid,
    record: &SealedRecordDto,
) -> Result<String, VaultError> {
    let envelope = Envelope {
        kid: record.content.kid.clone(),
        sealed: record.content.sealed.clone(),
    };
    open(
        keys,
        space,
        &record.kind,
        record.id,
        record.version,
        &envelope,
    )
}

impl State {
    /// Opens what is new in one space.
    pub(super) async fn read_space<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        info: SpaceDto,
        private: bool,
        file_budget: &mut usize,
    ) -> Result<(), Fault> {
        let id = info.id;
        if self
            .spaces
            .get(&id)
            .is_some_and(|held| !held.continues_as(&info))
        {
            self.closed
                .push(Problem::closed(info.target, &info.owner, &VaultError::Seal));
            if let Some(held) = self.spaces.remove(&id) {
                self.forget(held);
            }
            return Ok(());
        }
        let mut held = match self.spaces.remove(&id) {
            Some(held) if diverged(&info, held.info.history, held.seq, private) => {
                // A competing edit might have the same version as the old one. Read the
                // current server state from zero and never replay the old queue over it.
                self.resent.retain(|lost| lost.space != id);
                self.forget(held);
                let mut fresh = Held::new(info, None);
                fresh.copy = Copy::Preserved;
                fresh
            }
            // The server lost changes, for example with a restored database.
            Some(mut held) if held.seq > info.seq && info.owner.id == self.account => {
                held.start_again();
                Held { info, ..held }
            }
            Some(held) if held.seq > info.seq => {
                self.went_back = true;
                api.0.drop_kept(id).await;
                let group = held.group.clone();
                self.forget(held);
                Held::new(info, group)
            }
            Some(held) => Held { info, ..held },
            None => Held::new(info, None),
        };
        let kid = |held: &Held| Some(held.group.as_ref()?.keys().kid().to_string());
        let known = kid(&held);
        if held.is_shared() && (held.group.is_none() || self.stale) {
            let access = self.access();
            let opened = self
                .circle
                .open_group(api, id, held.info.owner.id, access)
                .await;
            match opened {
                Ok(group) => held.group = Some(group),
                Err(Fault::Vault(error)) => {
                    self.closed
                        .push(Problem::closed(held.info.target, &held.info.owner, &error));
                }
                // An owner can still be finishing creation on another device.
                Err(fault) if fault.is_missing() && held.info.owner.id == self.account => {}
                Err(fault) => {
                    self.spaces.insert(id, held);
                    return Err(fault);
                }
            }
        }
        if let Some(group) = &held.group
            && held.info.owner.id == self.account
            && group.needs_renewal(&self.circle.identity)?
        {
            held.sharing_pending = true;
        }
        let result = if held.is_shared() && held.group.is_none() {
            Ok(())
        } else {
            self.read_records(api, &mut held, private, file_budget)
                .await
        };
        if result.is_ok() {
            // A page can include changes made after the space list was read.
            held.info.seq = held.seq;
        }
        if result.is_ok() && known.is_some() && known == kid(&held) {
            held.settled = known;
        }
        if held.group.is_some() || !held.is_shared() {
            self.spaces.insert(id, held);
        }
        result
    }

    async fn read_records<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        private: bool,
        file_budget: &mut usize,
    ) -> Result<(), Fault> {
        let id = held.info.id;
        let earlier = self.read_kept(api, held, private).await?;
        let through = held.info.seq;
        while held.seq < through {
            let after = held.seq;
            let path = format!("{SEALED}/spaces/{id}/records?after={after}&limit={PAGE}");
            let mut page: Vec<SealedRecordDto> = api.list(path).await?;
            if page.first().is_none_or(|record| record.seq <= after)
                || !page.windows(2).all(|rows| rows[0].seq < rows[1].seq)
            {
                return Err(Fault::Refused(Reply::error(
                    503,
                    "The server did not finish sending this space. Try again.".to_owned(),
                    "TEMPORARILY_UNAVAILABLE",
                )));
            }
            if held.copy == Copy::Whole
                && id == self.account
                && page
                    .iter()
                    .any(|record| record.kind == RecordKind::Inbox.as_str() && record.removed)
            {
                // Keep the last sealed copy until the account can be read again.
                held.copy = Copy::Dropped;
            }
            // Verify removals before overwriting the last local copy.
            self.open_page(api, held, &page).await?;
            if held.copy == Copy::Whole {
                for record in &mut page {
                    record.cached_history = Some(held.info.history);
                }
                if !api.0.keep(id, &page).await {
                    held.copy = Copy::Dropped;
                }
            }
        }
        // Successful replays of other rows advance the restored server. On a
        // restart this looks like a fork, so do not resend anything automatically.
        // Still name attachments missing from the restored records.
        if *file_budget > 0
            && held.info.owner.id == self.account
            && held.has_preserved_copy()
            && !held.earlier_files.finished
        {
            let rows = match earlier {
                Some(rows) => rows,
                None => api.0.kept(id).await,
            };
            self.read_earlier_files(held, &rows, file_budget);
        }
        self.find_lost(held);
        Ok(())
    }

    /// Opens the copy of the last start. Returns it when it belongs to another history.
    async fn read_kept<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        private: bool,
    ) -> Result<Option<Vec<SealedRecordDto>>, Fault> {
        if held.seq != 0 || held.copy != Copy::Whole {
            return Ok(None);
        }
        let id = held.info.id;
        let kept = api.0.kept(id).await;
        let is_ahead = kept.last().is_some_and(|last| last.seq > held.info.seq);
        let fork = kept.last().is_some_and(|last| {
            last.cached_history.is_some_and(|history| {
                self.went_back |= history != held.info.history;
                diverged(&held.info, history, last.seq, private)
            })
        });
        if fork {
            self.went_back = true;
            held.copy = Copy::Preserved;
            return Ok(Some(kept));
        }
        if is_ahead && held.info.owner.id != self.account {
            self.went_back = true;
            api.0.drop_kept(id).await;
        } else if held.again.is_none() {
            self.open_page(api, held, &kept).await?;
            if is_ahead {
                held.start_again();
            }
        }
        Ok(None)
    }

    /// After reading everything again, what was not found is what the server lost.
    fn find_lost(&mut self, held: &mut Held) {
        let Some(found) = held.again.take() else {
            return;
        };
        self.went_back = true;
        let space = held.info.id;
        held.records.retain(|key, kept| {
            if found.contains(key) {
                return true;
            }
            if kept.usable {
                kept.version = 0;
                self.resent.push(Resent {
                    space,
                    key: *key,
                    version: 0,
                    missing: false,
                });
            }
            kept.usable
        });
    }

    /// The key of a record. A key that is not known yet may have come with a change of the group
    /// or a replacement of the account's key since.
    async fn find_key<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        kid: &str,
    ) -> Result<Result<Keys, VaultError>, Fault> {
        if let Ok(keys) = held.key(self, kid) {
            return Ok(Ok(keys));
        }
        let space = held.info.id;
        let lookup = (space, kid.to_owned());
        if self.unknown.contains(&lookup) {
            return Ok(Err(VaultError::OtherKey));
        }
        if held.is_shared() {
            let access = self.access();
            match self
                .circle
                .open_group(api, space, held.info.owner.id, access)
                .await
            {
                Ok(group) => held.group = Some(group),
                Err(Fault::Vault(error)) => return Ok(Err(error)),
                Err(fault) => return Err(fault),
            }
        } else {
            self.require_current_key(api).await?;
        }
        let key = held.key(self, kid);
        if matches!(key, Err(VaultError::OtherKey)) {
            self.unknown.insert(lookup);
        }
        Ok(key)
    }

    async fn open_page<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        page: &[SealedRecordDto],
    ) -> Result<(), Fault> {
        let space = held.info.id;
        for record in page {
            let Ok(kind) = record.kind.parse::<RecordKind>() else {
                return Err(Fault::Answer(format!("unknown kind {}", record.kind)));
            };
            if (kind == RecordKind::Chat && held.is_shared())
                || (kind == RecordKind::Inbox
                    && (space != self.account || record.id != self.account))
            {
                // An account's private records never come from a group, including removals.
                held.seq = held.seq.max(record.seq);
                continue;
            }
            if record.version < 1 {
                return Err(Fault::Answer("invalid record version".to_owned()));
            }
            let key = (kind.as_str(), record.id);
            let is_planted = !held.may_hold(&key);
            if let Some(found) = &mut held.again {
                found.insert(key);
            }
            if self.is_known(held, key, record) {
                held.seq = held.seq.max(record.seq);
                continue;
            }
            let content = self.read_content(api, held, record).await?;
            held.seq = held.seq.max(record.seq);
            if record.removed && content.is_err() {
                self.went_back = true;
                if let Some(repair) = held.unverified_removal(key, record) {
                    self.resent.push(repair);
                }
                continue;
            }
            let kept = Kept {
                version: record.version,
                kid: record.content.kid.clone(),
                removed: record.removed,
                usable: content.is_ok() && !is_planted,
            };
            held.records.insert(key, kept);
            if is_planted {
                tracing::warn!(kind = key.0, record_id = %key.1, "client.record.planted");
                continue;
            }
            match content {
                Ok(content) => self.unapplied.push(Opened {
                    space,
                    owner: held.info.owner.id,
                    key,
                    content,
                }),
                Err(error) => {
                    tracing::warn!(kind = key.0, record_id = %key.1, %error, "client.record.unreadable");
                }
            }
        }
        Ok(())
    }
    /// Whether nothing is new about a record, or the server went back to an older version of it.
    fn is_known(&mut self, held: &mut Held, key: RecordKey, record: &SealedRecordDto) -> bool {
        let owned = held.info.owner.id == self.account;
        let Some(known) = held.records.get_mut(&key) else {
            return false;
        };
        // A local write has already been checked. An unconfirmed removal still
        // needs verification before it can replace the cached envelope.
        if known.version == record.version && !record.removed {
            if known.removed {
                self.went_back = true;
                if held.copy == Copy::Whole {
                    held.copy = Copy::Dropped;
                }
            }
            return true;
        }
        if known.version <= record.version {
            return false;
        }
        self.went_back = true;
        if !known.usable || !owned {
            return false;
        }
        held.copy = Copy::Outdated;
        known.version = record.version;
        self.resent.push(Resent {
            space: held.info.id,
            key,
            version: record.version,
            missing: false,
        });
        true
    }

    /// The content of a record, or `None` for a removal that a device with the key made.
    async fn read_content<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        record: &SealedRecordDto,
    ) -> Result<Result<Option<String>, VaultError>, Fault> {
        if record.removed && record.kind == RecordKind::Inbox.as_str() {
            // An inbox is updated in place and never removed while encryption is on.
            return Ok(Err(VaultError::Damaged));
        }
        let kid = &record.content.kid;
        let keys = self.find_key(api, held, kid).await?;
        if held.is_shared() && held.has_former_key(self, kid) {
            return Ok(Err(VaultError::OtherKey));
        }
        let plain = keys.and_then(|keys| open_record(&keys, held.info.id, record));
        Ok(
            plain.and_then(|plain| match (record.removed, plain.as_str()) {
                (true, "null") => Ok(None),
                (true, _) | (false, "null") => Err(VaultError::Damaged),
                (false, _) => Ok(Some(plain)),
            }),
        )
    }
}
