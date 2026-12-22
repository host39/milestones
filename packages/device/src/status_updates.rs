use std::cmp::Reverse;
use std::collections::BTreeMap;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    DomainResult, PaginatedResult, PaginationOptions, Shared, StatusUpdate, StatusUpdateFields,
    StatusUpdateRepository,
};
use uuid::Uuid;

use crate::store::{Data, Store, page};

fn record(target: Shared) -> Uuid {
    match target {
        Shared::Goal(id) | Shared::Project(id) => id,
    }
}

impl Data {
    /// Newest first.
    fn updates_of(&self, target: Shared) -> Vec<&StatusUpdate> {
        let mut updates: Vec<&StatusUpdate> = self
            .updates
            .values()
            .filter(|update| update.target == target)
            .collect();
        updates.sort_by_key(|update| Reverse((update.created_at, update.id)));
        updates
    }

    fn has_update(&self, target: Shared, id: Uuid) -> bool {
        self.updates
            .get(id)
            .is_some_and(|update| update.target == target)
    }
}

#[async_trait]
impl StatusUpdateRepository for Store {
    async fn list(
        &self,
        _owner: Uuid,
        target: Shared,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<StatusUpdate>> {
        Ok(self.read(|data| page(data.updates_of(target), options, StatusUpdate::clone)))
    }

    async fn latest(&self, account: Uuid) -> DomainResult<Vec<StatusUpdate>> {
        Ok(self.read(|data| {
            let mut latest: BTreeMap<Uuid, &StatusUpdate> = BTreeMap::new();
            for update in data
                .updates
                .values()
                .filter(|update| data.role(account, update.target).is_some())
            {
                let newest = latest.entry(record(update.target)).or_insert(update);
                if (update.created_at, update.id) > (newest.created_at, newest.id) {
                    *newest = update;
                }
            }
            latest.into_values().cloned().collect()
        }))
    }

    async fn author(&self, _owner: Uuid, target: Shared, id: Uuid) -> DomainResult<Option<Uuid>> {
        Ok(self.read(|data| {
            data.updates
                .get(id)
                .filter(|update| update.target == target)
                .map(|update| update.author)
        }))
    }

    async fn add(&self, owner: Uuid, update: &StatusUpdate) -> DomainResult<bool> {
        self.write(|data| {
            let live = data.role(owner, update.target).is_some();
            if live {
                data.updates.set(update.id, update.clone());
            }
            Ok(live)
        })
    }

    async fn change(
        &self,
        _owner: Uuid,
        target: Shared,
        id: Uuid,
        fields: &StatusUpdateFields,
        at: Timestamp,
    ) -> DomainResult<bool> {
        self.write(|data| {
            let found = data.has_update(target, id);
            if found && let Some(update) = data.updates.edit(id) {
                update.fields = fields.clone();
                update.edited_at = Some(at);
            }
            Ok(found)
        })
    }

    async fn delete(&self, _owner: Uuid, target: Shared, id: Uuid) -> DomainResult<bool> {
        self.write(|data| {
            let found = data.has_update(target, id);
            if found {
                data.updates.remove(id);
            }
            Ok(found)
        })
    }
}
