//! Reads and opens the sealed records of the listed spaces.

use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::{
    ReadRecordsRequest, RecordPositionDto, SealedRecordDto, SpaceDto, SpaceRecordsDto,
};
use milestones_core::domains::sealed::{MAX_RECORD_READ_SPACES, RecordKind};
use milestones_device::rows::ProjectRow;
use rsauth::vault::{Envelope, Keys, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::open;
use crate::problem::Problem;
use crate::server::{Api, Reply, Server};
use crate::state::State;
use crate::sync::{Copy, FILES_PER_SYNC, Held, Kept, Opened, RecordKey, Resent, SEALED};

struct Reading {
    held: Held,
    // A complete reread may contain records sealed under earlier group keys.
    admit: bool,
    earlier: Option<Vec<SealedRecordDto>>,
}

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

fn sharing_changed() -> Fault {
    Fault::rule(
        "Sharing changed while reading your records. Try again.",
        "SHARING_CONFLICT",
    )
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

fn incomplete_records() -> Fault {
    Fault::Refused(Reply::error(
        503,
        "The server did not finish sending this space. Try again.".to_owned(),
        "TEMPORARILY_UNAVAILABLE",
    ))
}

impl State {
    pub(super) async fn read_spaces<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        spaces: Vec<SpaceDto>,
        private: bool,
        retry: Option<Uuid>,
    ) -> Result<Option<Uuid>, Fault> {
        let mut reading = Vec::with_capacity(spaces.len());
        let result = async {
            for info in spaces {
                if let Some(previous) = self.deferred.remove(&info.id) {
                    self.spaces.insert(info.id, previous);
                }
                if retry == Some(info.id)
                    && self.spaces.get(&info.id).is_some_and(|held| {
                        held.info.history != info.history || held.info.seq > info.seq
                    })
                    && let Some(held) = self.spaces.remove(&info.id)
                {
                    // A rewind cannot resolve the record that triggered the retry.
                    self.give_up(api, held, incomplete_records()).await?;
                    continue;
                }
                if let Some(space) = self.prepare(api, info, private).await? {
                    reading.push(Some(space));
                }
            }
            self.read_pages(api, &mut reading, retry.is_none()).await
        }
        .await;
        let mut file_budget = FILES_PER_SYNC;
        for mut space in reading.into_iter().flatten() {
            if matches!(result, Ok(None)) {
                if space.held.seq >= space.held.info.seq {
                    self.finish(api, &mut space, &mut file_budget).await;
                } else if retry == Some(space.held.info.id) {
                    self.give_up(api, space.held, incomplete_records()).await?;
                    continue;
                } else {
                    // An incomplete group read must not advance its key ring checkpoint.
                    space.held.cache_position = None;
                }
                space.held.info.seq = space.held.seq;
            }
            self.spaces.insert(space.held.info.id, space.held);
        }
        result
    }

    async fn prepare<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        info: SpaceDto,
        private: bool,
    ) -> Result<Option<Reading>, Fault> {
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
            return Ok(None);
        }
        let mut held = match self.spaces.remove(&id) {
            Some(held) if diverged(&info, held.info.history, held.seq, private) => {
                // A competing edit might have the same version as the old one. Read the
                // current server state from zero and never replay the old queue over it.
                self.resent.retain(|lost| lost.space != id);
                self.forget(held);
                let mut fresh = Held::new(info);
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
                self.forget(held);
                Held::new(info)
            }
            Some(held) => Held { info, ..held },
            None => Held::new(info),
        };
        let earlier = match self.read_kept(api, &mut held, private).await {
            Ok(earlier) => earlier,
            Err(fault) => {
                self.give_up(api, held, fault).await?;
                return Ok(None);
            }
        };
        let admit = held.is_shared() && held.seq > 0;
        Ok(Some(Reading {
            held,
            admit,
            earlier,
        }))
    }

    async fn read_pages<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        reading: &mut [Option<Reading>],
        can_refresh: bool,
    ) -> Result<Option<Uuid>, Fault> {
        let mut stopped = HashSet::new();
        loop {
            let batch: Vec<_> = reading
                .iter()
                .enumerate()
                .filter_map(|(index, space)| {
                    let held = &space.as_ref()?.held;
                    let id = held.info.id;
                    (held.seq < held.info.seq && !stopped.contains(&id)).then_some((
                        index,
                        RecordPositionDto {
                            id,
                            after: held.seq,
                        },
                    ))
                })
                .take(MAX_RECORD_READ_SPACES)
                .collect();
            if batch.is_empty() {
                return Ok(None);
            }
            let request = ReadRecordsRequest {
                spaces: batch.iter().map(|&(_, position)| position).collect(),
            };
            let answer: Vec<SpaceRecordsDto> =
                api.post_list(format!("{SEALED}/records"), &request).await?;
            if answer.is_empty() {
                if batch
                    .iter()
                    .any(|(_, position)| position.id == self.account)
                {
                    // The account's own space cannot disappear from its active vault.
                    return Err(incomplete_records());
                }
                // Removals between the two requests can leave a whole batch without records.
                stopped.extend(batch.iter().map(|(_, position)| position.id));
                continue;
            }
            let mut asked: HashMap<_, _> = batch
                .into_iter()
                .map(|(index, position)| (position.id, (index, position.after)))
                .collect();
            let mut pages = Vec::with_capacity(answer.len());
            for page in answer {
                let (index, after) = asked.remove(&page.space_id).ok_or_else(|| {
                    Fault::Answer("unexpected space in a records page".to_owned())
                })?;
                if page
                    .records
                    .first()
                    .is_none_or(|record| record.seq <= after)
                    || !page
                        .records
                        .windows(2)
                        .all(|rows| rows[0].seq < rows[1].seq)
                {
                    return Err(Fault::Answer(
                        "invalid positions in a records page".to_owned(),
                    ));
                }
                pages.push((index, after, page.records));
            }
            pages.sort_unstable_by_key(|(index, _, _)| *index);
            for (index, after, mut page) in pages {
                let space = reading[index].as_mut().expect("validated records space");
                if space.held.is_shared() {
                    page.truncate(page.partition_point(|record| record.seq <= space.held.info.seq));
                }
                if page.is_empty() {
                    let space = reading[index].take().expect("validated records space");
                    self.give_up(api, space.held, incomplete_records()).await?;
                    continue;
                }
                if can_refresh && space.held.info.owner.id != self.account {
                    // Check each distinct key before the page advances the cursor.
                    // A known key still has to pass the original mark in read_content.
                    let mut checked = HashSet::new();
                    if page.iter().any(|record| {
                        let kid = &record.content.kid;
                        checked.insert(kid) && space.held.key(self, kid).is_err()
                    }) {
                        return Ok(Some(space.held.info.id));
                    }
                }
                if let Err(fault) = self.keep_page(api, space, after, page).await {
                    let space = reading[index].take().expect("validated records space");
                    self.give_up(api, space.held, fault).await?;
                }
            }
        }
    }

    async fn keep_page<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        space: &mut Reading,
        after: i64,
        mut page: Vec<SealedRecordDto>,
    ) -> Result<(), Fault> {
        let held = &mut space.held;
        let id = held.info.id;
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
        self.open_page(api, held, &page, space.admit).await?;
        if held.copy == Copy::Whole {
            for record in &mut page {
                record.cached_history = Some(held.info.history);
            }
            if api.0.keep(id, after, &page).await {
                held.cache_position = Some(held.seq);
            } else {
                held.copy = Copy::Dropped;
            }
        }
        Ok(())
    }

    async fn give_up<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: Held,
        fault: Fault,
    ) -> Result<(), Fault> {
        let id = held.info.id;
        if held.info.owner.id == self.account {
            self.spaces.insert(id, held);
            return Err(fault);
        }
        if fault.is_temporary_read() || fault.code() == "SHARING_CONFLICT" {
            self.closed.push(Problem::unavailable(&held.info));
            let mut previous = Held::new(held.info.clone());
            if held.has_preserved_copy() {
                previous.copy = Copy::Preserved;
            }
            self.deferred.insert(id, previous);
            self.forget(held);
        } else if fault.is_missing() {
            // A seat can disappear while the device is reading its group.
            self.forget(held);
            api.0.drop_kept(id).await;
        } else {
            self.spaces.insert(id, held);
            return Err(fault);
        }
        Ok(())
    }

    async fn finish<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        space: &mut Reading,
        file_budget: &mut usize,
    ) {
        let held = &mut space.held;
        // Successful replays of other rows advance the restored server. On a
        // restart this looks like a fork, so do not resend anything automatically.
        // Still name attachments missing from the restored records.
        if *file_budget > 0
            && held.info.owner.id == self.account
            && held.has_preserved_copy()
            && !held.earlier_files.finished
        {
            let rows = match space.earlier.take() {
                Some(rows) => rows,
                None => api.0.kept(held.info.id).await,
            };
            self.read_earlier_files(held, &rows, file_budget);
        }
        self.find_lost(held);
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
            self.open_page(api, held, &kept, false).await?;
            if is_ahead {
                held.start_again();
            } else if held.copy == Copy::Whole && !kept.is_empty() {
                held.cache_position = Some(held.seq);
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
        self.unplaced = true;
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
        if held.is_shared() && held.info.owner.id != self.account {
            // A failed guest page keeps its trusted copy and retries with a fresh group view.
            return Err(sharing_changed());
        }
        if self.unknown.contains(&lookup) {
            return Ok(Err(VaultError::OtherKey));
        }
        if held.is_shared() {
            self.unknown.insert(lookup);
            return Err(sharing_changed());
        }
        self.require_current_key(api).await?;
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
        admit: bool,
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
            if self.is_known(held, key, record, admit) {
                held.seq = held.seq.max(record.seq);
                continue;
            }
            let content = self.read_content(api, held, record, admit).await?;
            held.seq = held.seq.max(record.seq);
            if record.removed && content.is_err() {
                self.went_back = true;
                self.unplaced = true;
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
            if held.is_shared() && !kept.usable && held.copy == Copy::Whole {
                // Local reads can use historical keys. Never let a rejected page
                // or a later page past this gap become part of that trusted copy.
                held.copy = Copy::Dropped;
            }
            held.records.insert(key, kept);
            self.unplaced = true;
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
    fn is_known(
        &mut self,
        held: &mut Held,
        key: RecordKey,
        record: &SealedRecordDto,
        admit: bool,
    ) -> bool {
        let owned = held.info.owner.id == self.account;
        let Some(known) = held.records.get_mut(&key) else {
            return false;
        };
        // A local write has already been checked. An unconfirmed removal still
        // needs verification before it can replace the cached envelope.
        if known.version == record.version && !record.removed {
            // Even an unchanged version can carry a different envelope into the cache.
            if admit
                && self
                    .groups
                    .admit(&held.info.id.to_string(), &record.content.kid)
                    .is_err()
            {
                return false;
            }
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
        if held.copy != Copy::Preserved {
            held.copy = Copy::Outdated;
        }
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
        admit: bool,
    ) -> Result<Result<Option<String>, VaultError>, Fault> {
        if record.removed && record.kind == RecordKind::Inbox.as_str() {
            // An inbox is updated in place and never removed while encryption is on.
            return Ok(Err(VaultError::Damaged));
        }
        let kid = &record.content.kid;
        let keys = if admit {
            match self.groups.admit(&held.info.id.to_string(), kid) {
                Err(VaultError::OtherKey) if held.key(self, kid).is_err() => {
                    self.find_key(api, held, kid).await?
                }
                result => result,
            }
        } else {
            self.find_key(api, held, kid).await?
        };
        let plain = keys.and_then(|keys| open_record(&keys, held.info.id, record));
        Ok(
            plain.and_then(|plain| match (record.removed, plain.as_str()) {
                (true, "null") => Ok(None),
                (true, _) | (false, "null") => Err(VaultError::Damaged),
                (false, _) => {
                    if record.kind == RecordKind::Project.as_str()
                        && let Some(parent) = held.info.target.and_then(|target| target.goal_id)
                    {
                        let project: ProjectRow =
                            serde_json::from_str(&plain).map_err(|_| VaultError::Damaged)?;
                        if project.header.goal_id() != Some(parent) {
                            return Err(VaultError::Seal);
                        }
                    }
                    Ok(Some(plain))
                }
            }),
        )
    }
}
