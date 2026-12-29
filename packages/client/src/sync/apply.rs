//! Puts what was read into the store, and refuses what does not belong there.

use std::collections::{HashMap, HashSet};

use milestones_core::domains::sealed::RecordKind;
use milestones_device::Store;
use uuid::Uuid;

use crate::state::State;
use crate::sync::{Held, RecordKey, space_order};

impl State {
    pub(super) fn is_elsewhere(&self, space: Uuid, owner: Uuid, key: &RecordKey) -> bool {
        self.spaces.iter().any(|(id, held)| {
            *id != space
                && (owner != self.account || held.info.owner.id == owner)
                && held.live(key).is_some_and(|kept| kept.usable)
        })
    }

    pub(super) fn owned_keys(&self) -> HashSet<RecordKey> {
        self.spaces
            .values()
            .filter(|held| held.info.owner.id == self.account)
            .flat_map(|held| held.records.keys().copied())
            .collect()
    }

    /// Puts what was read into the store.
    pub(super) fn apply(&mut self, store: &Store) {
        // Only the last version of a record counts.
        let mut owned = self.owned_keys();
        let mut pending = std::mem::take(&mut self.unapplied);
        owned.extend(
            pending
                .iter()
                .filter(|item| item.owner == self.account)
                .map(|item| item.key),
        );
        for held in self
            .spaces
            .values_mut()
            .filter(|held| held.info.owner.id != self.account)
        {
            for (key, kept) in &mut held.records {
                if owned.contains(key) {
                    kept.usable = false;
                }
            }
        }
        pending.sort_by_key(|item| space_order(self.account, item.owner, item.space));
        let mut last: HashMap<(Uuid, RecordKey), Option<String>> = HashMap::new();
        let mut order = Vec::new();
        for item in pending {
            if item.owner != self.account && owned.contains(&item.key) {
                continue;
            }
            order.push((item.space, item.owner, item.key));
            last.insert((item.space, item.key), item.content);
        }
        let mut rows = Vec::new();
        let mut removals = Vec::new();
        let mut contested = Vec::new();
        for (space, owner, key) in order {
            match last.remove(&(space, key)) {
                None => {}
                Some(None) => {
                    if !self.is_elsewhere(space, owner, &key) {
                        rows.push((space, key, None));
                    }
                    removals.push((space, key));
                }
                Some(content) if self.is_shared(space) && self.is_elsewhere(space, owner, &key) => {
                    contested.push((space, key, content));
                }
                Some(content) => rows.push((space, key, content)),
            }
        }
        self.load(store, &rows);

        // Someone removed a dependency from one of the two projects it connects.
        let mut rows: Vec<_> = removals
            .into_iter()
            .filter(|(space, key)| {
                key.0 == RecordKind::Dependency.as_str() && self.is_at_home(store, *space, key)
            })
            .map(|(space, key)| (space, key, None))
            .collect();
        for (space, key, content) in contested {
            if self.is_at_home(store, space, &key) {
                rows.push((space, key, content));
            } else {
                self.refuse(space, &key);
            }
        }
        self.load(store, &rows);
        self.refuse_strangers(store);
    }

    /// Whoever may write to a shared space could also put something there that is not in it.
    fn refuse_strangers(&mut self, store: &Store) {
        let mut strangers = Vec::new();
        for (space, held) in self.spaces.iter().filter(|(_, held)| held.is_shared()) {
            for (key, kept) in &held.records {
                if !kept.removed
                    && kept.usable
                    && !self.is_elsewhere(*space, held.info.owner.id, key)
                    && !self.is_at_home(store, *space, key)
                {
                    strangers.push((*space, *key, None));
                }
            }
        }
        self.load(store, &strangers);
        for (space, key, _) in strangers {
            self.refuse(space, &key);
        }
    }

    pub(super) fn load(&mut self, store: &Store, rows: &[(Uuid, RecordKey, Option<String>)]) {
        for (space, key, content) in rows {
            let content = content.as_deref().map(str::as_bytes);
            if let Err(error) = store.load([(key.0, key.1, content)]) {
                tracing::warn!(kind = key.0, record_id = %key.1, %error, "client.record.invalid");
                self.refuse(*space, key);
            }
        }
    }

    pub(super) fn is_shared(&self, space: Uuid) -> bool {
        self.spaces.get(&space).is_some_and(Held::is_shared)
    }

    fn is_at_home(&self, store: &Store, space: Uuid, key: &RecordKey) -> bool {
        // What is in a space that ends goes back to the account.
        let home = if self.ending.contains(&space) {
            self.account
        } else {
            space
        };
        self.spaces
            .get(&space)
            .is_some_and(|held| store.belongs(key.0, key.1, home, held.info.owner.id))
    }

    fn refuse(&mut self, space: Uuid, key: &RecordKey) {
        if let Some(kept) = self
            .spaces
            .get_mut(&space)
            .and_then(|held| held.records.get_mut(key))
        {
            tracing::warn!(kind = key.0, record_id = %key.1, "client.record.refused");
            kept.usable = false;
        }
    }
}
