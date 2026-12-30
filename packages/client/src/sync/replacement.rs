//! Send a private snapshot and the owned histories the person agreed to replace.

use std::collections::BTreeSet;

use milestones_contracts::sealed::{
    ArchiveOperationDto, BackupReplacementDto, EnvelopeDto, SaveSealedRequest, SealedChangeDto,
};
use milestones_device::Store;
use rsauth::vault::Envelope;

use crate::fault::Fault;
use crate::keys::seal;
use crate::server::{Api, Server};
use crate::state::State;
use crate::sync::{SEALED, Upload};

impl State {
    pub(crate) async fn replace_snapshot<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        position: BackupReplacementDto,
    ) -> Result<(), Fault> {
        let own = self
            .spaces
            .get(&self.account)
            .ok_or_else(|| Fault::Answer("missing private space".to_owned()))?;
        let rows: BTreeSet<_> = store.replacement_rows(self.account).into_iter().collect();
        let omissions = own
            .records
            .iter()
            .filter(|(key, kept)| !kept.removed && !rows.contains(key))
            .map(|(&key, _)| key);
        let feed_removals = self
            .spaces
            .values()
            .filter(|space| space.is_shared() && space.info.owner.id == self.account)
            .flat_map(|space| &space.records)
            .filter(|((kind, _), kept)| {
                matches!(*kind, "project" | "work" | "label") && kept.usable && !kept.removed
            })
            .map(|(&key, _)| key);
        let all: BTreeSet<_> = omissions
            .chain(feed_removals)
            .chain(rows.iter().copied())
            .collect();
        let mut batch = SaveSealedRequest {
            changes: Vec::new(),
            archive: Some(ArchiveOperationDto::Replace),
            transfer: None,
            replacement: Some(position),
            sharing: None,
        };
        let mut size = serde_json::to_vec(&batch)?.len();
        for (kind, id) in all {
            let item = if rows.contains(&(kind, id)) {
                store.content(kind, id)?
            } else {
                None
            };
            let version = own
                .records
                .get(&(kind, id))
                .map_or(0, |row| row.version)
                .checked_add(1)
                .ok_or_else(|| Fault::Answer("record version too large".to_owned()))?;
            let file_id = item.as_ref().and_then(|row| row.file);
            let text = item
                .as_ref()
                .map_or(Ok("null"), |row| std::str::from_utf8(&row.bytes))
                .map_err(|error| Fault::Answer(error.to_string()))?;
            let Envelope { kid, sealed } =
                seal(&self.ring.current, self.account, kind, id, version, text)?;
            let change = SealedChangeDto {
                id,
                version,
                space_id: self.account,
                history: own.info.history,
                expected_seq: None,
                kind: kind.to_owned(),
                content: EnvelopeDto { kid, sealed },
                removed: item.is_none(),
                file_id,
            };
            size += serde_json::to_vec(&change)?.len() + usize::from(!batch.changes.is_empty());
            Upload::Whole.route(batch.changes.len() + 1, size)?;
            batch.changes.push(change);
        }
        api.send("POST", format!("{SEALED}/restore"), &batch)
            .await?;
        store.confirm();
        let position = batch.replacement.expect("snapshot positions");
        for space in position.spaces {
            let held = self.spaces.remove(&space.id);
            let preserved = held.as_ref().is_some_and(|held| held.has_preserved_copy());
            if let Some(held) = held {
                self.forget(held);
            }
            if !preserved {
                api.0.drop_kept(space.id).await;
            }
            self.resent.retain(|lost| lost.space != space.id);
        }
        self.behind = true;
        Ok(())
    }
}
