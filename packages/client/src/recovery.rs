//! A device may export the earlier planning records it owns.
//! Never apply it to the active store or ask the server to resolve a past sharing relationship.

use std::collections::{HashMap, HashSet};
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
use crate::state::State;
use crate::sync::{EarlierRings, open_record, shared};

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

struct ReviewedCopy<'a> {
    space: Uuid,
    history: Uuid,
    rows: &'a [SealedRecordDto],
}

fn receipt(account: Uuid, copies: &[ReviewedCopy<'_>]) -> Result<String, Fault> {
    let mut remaining_bytes = LIMIT;
    let mut remaining_rows = 100_000_usize;
    let mut hash = Sha256::new().chain_update(account.as_bytes());
    let mut copies: Vec<_> = copies.iter().collect();
    copies.sort_unstable_by_key(|copy| copy.space);
    if copies.is_empty() || copies.windows(2).any(|pair| pair[0].space == pair[1].space) {
        return Err(incomplete());
    }
    for copy in copies {
        if copy.rows.is_empty() {
            return Err(incomplete());
        }
        remaining_rows = remaining_rows
            .checked_sub(copy.rows.len())
            .ok_or_else(incomplete)?;
        hash.update(copy.space.as_bytes());
        hash.update(copy.history.as_bytes());
        hash.update((copy.rows.len() as u64).to_be_bytes());
        for row in copy.rows {
            let bytes = serde_json::to_vec(row)?;
            remaining_bytes = remaining_bytes
                .checked_sub(bytes.len())
                .ok_or_else(incomplete)?;
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
    }
    Ok(hex::encode(hash.finalize()))
}

fn included(kind: RecordKind) -> bool {
    !matches!(
        kind,
        RecordKind::Attachment
            | RecordKind::Comment
            | RecordKind::StatusUpdate
            | RecordKind::Chat
            | RecordKind::Inbox
    )
}

struct LocalCopy {
    space: Uuid,
    history: Uuid,
    rows: Vec<SealedRecordDto>,
}

impl<S: Server> Engine<S> {
    async fn reviewed_copies(&self, state: &State) -> Result<Vec<LocalCopy>, Fault> {
        let known = state.earlier_copies();
        if known.is_empty() {
            return Err(changed());
        }
        let mut copies = Vec::with_capacity(known.len());
        for (space, history) in known {
            copies.push(LocalCopy {
                space,
                history,
                rows: self.server.kept(space).await,
            });
        }
        Ok(copies)
    }

    /// A merge-only archive of earlier planning records from owned spaces.
    pub async fn previous_backup(&self) -> Result<(Vec<u8>, String), Fault> {
        let state = self.lock().await;
        let account = self.account();
        let copies = self.reviewed_copies(&state).await?;
        let evidence: Vec<_> = copies
            .iter()
            .map(|copy| ReviewedCopy {
                space: copy.space,
                history: copy.history,
                rows: &copy.rows,
            })
            .collect();
        let receipt = receipt(account, &evidence)?;
        let old = Store::default();
        let earlier = EarlierRings::new();
        let mut owned: Vec<_> = state
            .spaces
            .values()
            .chain(state.deferred.values())
            .filter(|held| held.info.owner.id == account)
            .map(|held| Space {
                id: held.info.id,
                owner: account,
                account,
                role: Role::Owner,
                target: held.info.target.map(shared),
                members: Vec::new(),
            })
            .collect();
        for &lost in &state.lost_copies {
            if owned.iter().any(|space| space.id == lost) {
                continue;
            }
            let target = state
                .owned_snapshot_target(lost, &earlier)
                .ok_or_else(incomplete)?;
            owned.push(Space {
                id: lost,
                owner: account,
                account,
                role: Role::Owner,
                target: Some(shared(target)),
                members: Vec::new(),
            });
        }
        old.set_spaces(owned, Vec::new());

        let excluded: HashSet<_> = copies.iter().map(|copy| copy.space).collect();
        let mut context = HashSet::new();
        for (space, (kind, id)) in state.archive_context(&excluded) {
            if !self.store.belongs(kind, id, space, account)
                || !included(kind.parse().map_err(|_| incomplete())?)
                || !context.insert((kind, id))
            {
                continue;
            }
            if let Some(row) = self.store.content(kind, id).map_err(|_| incomplete())? {
                old.load([(kind, id, Some(row.bytes.as_ref()))])
                    .map_err(|_| incomplete())?;
            }
        }

        let mut rows = HashMap::new();
        let mut required = HashSet::new();
        let mut locations = Vec::new();
        let remembered = self.server.remembered().await;
        let other_rings = EarlierRings::new();
        for copy in &copies {
            let mut plaintext = (copy.space != account)
                .then(|| {
                    state
                        .open_earlier_group_copy(copy.space, &copy.rows, &earlier)
                        .or_else(|error| {
                            let seen = remembered.as_ref().ok_or(error)?;
                            state.open_newer_local_copy(copy.space, &copy.rows, seen, &other_rings)
                        })
                        .map(Vec::into_iter)
                })
                .transpose()
                .map_err(|_| incomplete())?;
            for row in &copy.rows {
                let shared_plain = plaintext.as_mut().and_then(Iterator::next);
                if row.removed {
                    continue;
                }
                let kind: RecordKind = row.kind.parse().map_err(|_| incomplete())?;
                if !included(kind) {
                    continue;
                }
                let plain = if let Some(plain) = shared_plain {
                    plain
                } else {
                    let keys = state.ring.key(&row.content.kid).map_err(|_| incomplete())?;
                    open_record(keys, copy.space, row).map_err(|_| incomplete())?
                };
                if matches!(
                    kind,
                    RecordKind::Goal | RecordKind::Project | RecordKind::Work
                ) {
                    required.insert(row.id);
                }
                let key = (kind.as_str(), row.id);
                if rows.get(&key).is_some_and(|other| other != &plain) {
                    return Err(incomplete());
                }
                rows.insert(key, plain);
                locations.push((copy.space, key));
            }
        }
        old.load(
            rows.iter()
                .map(|((kind, id), plain)| (*kind, *id, Some(plain.as_bytes()))),
        )
        .map_err(|_| incomplete())?;
        for (space, (kind, id)) in locations {
            if !old.belongs(kind, id, space, account) {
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
        let account = self.account();
        let copies = self.reviewed_copies(&state).await?;
        let evidence: Vec<_> = copies
            .iter()
            .map(|copy| ReviewedCopy {
                space: copy.space,
                history: copy.history,
                rows: &copy.rows,
            })
            .collect();
        if receipt(account, &evidence)? != reviewed {
            return Err(changed());
        }
        let rows: Vec<_> = copies
            .into_iter()
            .map(|copy| (copy.space, copy.rows))
            .collect();
        if !self.server.forget_reviewed(&rows).await {
            return Err(changed());
        }
        state.accepted_server_copy(&rows.iter().map(|(space, _)| *space).collect::<Vec<_>>());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use milestones_contracts::sealed::EnvelopeDto;

    use super::*;

    #[test]
    fn a_review_receipt_covers_every_space_and_history() {
        let account = Uuid::from_u128(1);
        let history = Uuid::from_u128(2);
        let project = Uuid::from_u128(3);
        let rows = |version| {
            [SealedRecordDto {
                cached_history: Some(history),
                kind: "project".to_owned(),
                id: project,
                version,
                seq: 1,
                content: EnvelopeDto {
                    kid: "key".to_owned(),
                    sealed: "record".to_owned(),
                },
                removed: false,
                file_id: None,
            }]
        };
        let first = rows(1);
        let other = rows(2);
        let reviewed = ReviewedCopy {
            space: account,
            history,
            rows: &first,
        };
        let second = ReviewedCopy {
            space: project,
            history,
            rows: &first,
        };
        let original = receipt(account, &[reviewed, second]).unwrap();
        let reviewed = || ReviewedCopy {
            space: account,
            history,
            rows: &first,
        };
        let second = |history, rows| ReviewedCopy {
            space: project,
            history,
            rows,
        };
        assert_eq!(
            receipt(account, &[second(history, &first), reviewed()]).unwrap(),
            original
        );
        assert_ne!(
            receipt(account, &[reviewed(), second(history, &other)]).unwrap(),
            original
        );
        assert_ne!(
            receipt(account, &[reviewed(), second(Uuid::from_u128(4), &first)]).unwrap(),
            original
        );
        assert_ne!(receipt(account, &[reviewed()]).unwrap(), original);
        assert!(receipt(account, &[reviewed(), reviewed()]).is_err());
    }
}
