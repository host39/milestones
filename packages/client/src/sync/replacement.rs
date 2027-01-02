//! Send a private snapshot and the owned histories the person agreed to replace.

use std::collections::{BTreeMap, BTreeSet};

use milestones_contracts::DetailsResponse;
use milestones_contracts::sealed::{
    ArchiveOperationDto, BackupReplacementDto, EnvelopeDto, SaveSealedRequest, SavedRecordsDto,
    SealedChangeDto,
};
use milestones_device::Store;
use rsauth::vault::Envelope;

use crate::fault::Fault;
use crate::keys::seal;
use crate::server::{Api, Server};
use crate::state::State;
use crate::sync::{SEALED, Upload};

const MAX_REPLACEMENT_GROUPS: usize = 2_000;

impl State {
    pub(crate) fn check_replacement_groups(
        &self,
        position: &BackupReplacementDto,
    ) -> Result<(), Fault> {
        let groups = position
            .spaces
            .iter()
            .filter(|place| place.id != self.account);
        if groups
            .clone()
            .any(|place| self.shut.contains_key(&place.id))
            || self.closed.iter().any(|problem| {
                problem.account == Some(self.account)
                    && problem
                        .target
                        .is_some_and(|target| self.shut.contains_key(&target.id))
            })
        {
            return Err(Fault::rule(
                "One of your shared goals or projects does not open. Solve this problem first.",
                "SHARING_UNAVAILABLE",
            ));
        }
        if groups.count() > MAX_REPLACEMENT_GROUPS {
            return Err(Fault::rule(
                "This account shares too much to replace it in one step. Stop sharing some goals first.",
                "SHARING_TOO_LARGE",
            ));
        }
        Ok(())
    }

    pub(crate) async fn replace_snapshot<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        position: BackupReplacementDto,
    ) -> Result<(), Fault> {
        let (sharing, plan) = self
            .replacement_publication(api, store)
            .await?
            .map_or((None, None), |publication| {
                (Some(publication.rows), publication.plan)
            });
        let own = self
            .spaces
            .get(&self.account)
            .ok_or_else(|| Fault::Answer("missing private space".to_owned()))?;
        let placed: BTreeMap<_, _> = sharing
            .iter()
            .flat_map(|batch| &batch.spaces)
            .map(|space| (space.target.id, space.history))
            .collect();
        let rows: BTreeSet<_> = store.replacement_rows(self.account).into_iter().collect();
        let mut writes = BTreeMap::new();
        for row in store
            .placed()
            .into_iter()
            .filter(|row| rows.contains(&(row.kind, row.id)))
        {
            let key = (row.kind, row.id);
            let spaces: Vec<_> = row
                .spaces
                .into_iter()
                .flatten()
                .filter(|id| *id == self.account || placed.contains_key(id))
                .collect();
            if spaces.is_empty() {
                writes.insert((self.account, key), true);
            } else {
                writes.extend(spaces.into_iter().map(|space| ((space, key), true)));
            }
        }
        let feed_removals = self
            .spaces
            .values()
            .filter(|space| space.has_target() && space.info.owner.id == self.account)
            .flat_map(|space| &space.records)
            .filter(|(key, kept)| {
                matches!(key.0, "project" | "work" | "label")
                    && kept.usable
                    && !kept.removed
                    && !rows.contains(key)
            });
        for (&key, _) in own
            .records
            .iter()
            .filter(|(_, kept)| !kept.removed)
            .chain(feed_removals)
        {
            writes.entry((self.account, key)).or_insert(false);
        }
        let mut batch = SaveSealedRequest {
            changes: Vec::new(),
            archive: Some(ArchiveOperationDto::Replace),
            transfer: None,
            replacement: Some(position),
            sharing,
        };
        let mut size = serde_json::to_vec(&batch)?.len();
        for ((space, (kind, id)), keep) in writes {
            let item = if keep { store.content(kind, id)? } else { None };
            let (version, history, keys) = if let Some(&history) = placed.get(&space) {
                let group = space.to_string();
                let keys = plan
                    .as_ref()
                    .and_then(|plan| plan.group(&group))
                    .or_else(|| self.groups.group(&group))
                    .ok_or_else(Self::sharing_unavailable)?
                    .keys();
                (1, history, keys)
            } else {
                let version = own
                    .records
                    .get(&(kind, id))
                    .map_or(0, |row| row.version)
                    .checked_add(1)
                    .ok_or_else(|| Fault::Answer("record version too large".to_owned()))?;
                (version, own.info.history, &self.ring.current)
            };
            let file_id = item.as_ref().and_then(|row| row.file);
            let text = item
                .as_ref()
                .map_or(Ok("null"), |row| std::str::from_utf8(&row.bytes))
                .map_err(|error| Fault::Answer(error.to_string()))?;
            let Envelope { kid, sealed } = seal(keys, space, kind, id, version, text)?;
            let change = SealedChangeDto {
                id,
                version,
                space_id: space,
                private_repair: false,
                history,
                expected_seq: (space != self.account).then_some(0),
                kind: kind.to_owned(),
                content: EnvelopeDto { kid, sealed },
                removed: item.is_none(),
                file_id,
            };
            size += serde_json::to_vec(&change)?.len() + usize::from(!batch.changes.is_empty());
            Upload::Whole.route(batch.changes.len() + 1, size)?;
            batch.changes.push(change);
        }
        Upload::Whole.route(batch.changes.len(), size)?;
        let reply = api
            .send("POST", format!("{SEALED}/restore"), &batch)
            .await?;
        if let Some(plan) = plan {
            let answer: DetailsResponse<SavedRecordsDto> = serde_json::from_slice(&reply.body)?;
            self.accept_group_receipt(*plan, answer.data.groups, None)?;
        }
        store.confirm();
        let position = batch.replacement.expect("snapshot positions");
        for space in position.spaces {
            let held = self.spaces.remove(&space.id);
            let preserved = self.lost_copies.contains(&space.id)
                || held.as_ref().is_some_and(|held| held.has_preserved_copy());
            if let Some(held) = held {
                self.forget(held);
            }
            if !preserved {
                api.0.drop_kept(space.id).await;
                self.record_snapshots.remove(&space.id);
            }
            self.resent.retain(|lost| lost.space != space.id);
            self.invited.retain(|(id, _)| *id != space.id);
        }
        self.behind = true;
        self.seen_account_history = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use milestones_contracts::sealed::SpacePositionDto;
    use rsauth::vault::{Keys, Memory, VaultError};
    use uuid::Uuid;

    use super::*;
    use crate::keys::{Circle, Ring};

    #[test]
    fn replacement_checks_unreadable_owned_groups_before_the_plan_limit() {
        let account = Uuid::from_u128(1);
        let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
        let circle = Circle::new(&account.to_string()).expect("identity");
        let mut state = State::new(account, ring, Memory::new(), circle);
        let slot = |id| SpacePositionDto {
            id: Uuid::from_u128(id),
            history: Uuid::from_u128(100_000 + id),
            seq: 0,
        };
        let limit = MAX_REPLACEMENT_GROUPS as u128;
        let mut position = BackupReplacementDto {
            key_id: state.ring.current.kid().to_string(),
            owned_revision: 0,
            spaces: (1..=limit + 1).map(slot).collect(),
        };
        let other_group = Uuid::from_u128(limit + 3);
        state.shut.insert(other_group, VaultError::Seal.into());
        state.check_replacement_groups(&position).expect("fits");

        position.spaces.push(slot(limit + 2));
        assert_eq!(
            state
                .check_replacement_groups(&position)
                .unwrap_err()
                .code(),
            "SHARING_TOO_LARGE"
        );
        state
            .shut
            .insert(Uuid::from_u128(2), VaultError::Seal.into());
        assert_eq!(
            state
                .check_replacement_groups(&position)
                .unwrap_err()
                .code(),
            "SHARING_UNAVAILABLE"
        );
    }
}
