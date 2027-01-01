use std::collections::{BTreeMap, btree_map::Entry};

use uuid::Uuid;

/// Rows by ID, with what is needed to undo the write in progress and to find what to upload.
pub(crate) struct Table<V> {
    rows: BTreeMap<Uuid, V>,
    /// Rows touched by the write in progress, as they were before it. `None` did not exist.
    undo: BTreeMap<Uuid, Option<V>>,
    /// Rows changed since the last upload, as the server has them.
    pending: BTreeMap<Uuid, Option<V>>,
}

impl<V> Default for Table<V> {
    fn default() -> Self {
        Self {
            rows: BTreeMap::new(),
            undo: BTreeMap::new(),
            pending: BTreeMap::new(),
        }
    }
}

impl<V: Clone> Table<V> {
    pub fn get(&self, id: Uuid) -> Option<&V> {
        self.rows.get(&id)
    }

    pub fn contains(&self, id: Uuid) -> bool {
        self.rows.contains_key(&id)
    }

    /// In ID order.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.rows.values()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (Uuid, &V)> {
        self.rows.iter().map(|(id, row)| (*id, row))
    }

    pub fn set(&mut self, id: Uuid, row: V) {
        let before = self.rows.insert(id, row);
        self.undo.entry(id).or_insert(before);
    }

    pub fn remove(&mut self, id: Uuid) {
        if let Some(before) = self.rows.remove(&id) {
            self.undo.entry(id).or_insert(Some(before));
        }
    }

    pub fn edit(&mut self, id: Uuid) -> Option<&mut V> {
        let row = self.rows.get_mut(&id)?;
        self.undo.entry(id).or_insert_with(|| Some(row.clone()));
        Some(row)
    }

    /// Reports whether the write touched this table.
    pub fn commit(&mut self) -> bool {
        let changed = !self.undo.is_empty();
        for (id, before) in std::mem::take(&mut self.undo) {
            self.pending.entry(id).or_insert(before);
        }
        changed
    }

    pub fn roll_back(&mut self) {
        restore(&mut self.rows, std::mem::take(&mut self.undo));
    }

    /// The rows to upload. `None` was removed.
    pub fn pending(&self) -> impl Iterator<Item = (Uuid, Option<&V>)> {
        self.pending.keys().map(|id| (*id, self.rows.get(id)))
    }

    pub fn replaced(&self) -> impl Iterator<Item = (&V, Option<&V>)> {
        self.pending
            .iter()
            .filter_map(|(id, before)| Some((before.as_ref()?, self.rows.get(id))))
    }

    /// The server has everything.
    pub fn confirm(&mut self) {
        self.pending.clear();
    }

    /// The server refused the upload: go back to what it has.
    pub fn revert(&mut self) {
        restore(&mut self.rows, std::mem::take(&mut self.pending));
    }

    /// The rows that the write in progress touched.
    pub fn touched(&self) -> Vec<Uuid> {
        self.undo.keys().copied().collect()
    }

    /// Whether anything other than what `same` ignores changed since the last upload.
    pub fn differs(&self, id: Uuid, same: impl Fn(&V, &V) -> bool) -> bool {
        match (self.pending.get(&id), self.rows.get(&id)) {
            (Some(Some(before)), Some(now)) => !same(before, now),
            (Some(None), None) | (None, _) => false,
            _ => true,
        }
    }

    /// Stores what the server has, which is nothing to upload.
    pub fn load(&mut self, id: Uuid, row: Option<V>) {
        match row {
            Some(row) => {
                self.rows.insert(id, row);
            }
            None => {
                self.rows.remove(&id);
            }
        }
    }
}

fn restore<V>(rows: &mut BTreeMap<Uuid, V>, before: BTreeMap<Uuid, Option<V>>) {
    for (id, row) in before {
        match (rows.entry(id), row) {
            (Entry::Occupied(mut entry), Some(row)) => {
                entry.insert(row);
            }
            (Entry::Occupied(entry), None) => {
                entry.remove();
            }
            (Entry::Vacant(entry), Some(row)) => {
                entry.insert(row);
            }
            (Entry::Vacant(_), None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_and_a_refused_upload_leave_no_trace() {
        let [kept, added, removed] = [1, 2, 3].map(Uuid::from_u128);
        let mut table = Table::default();
        table.load(kept, Some("kept"));
        table.load(removed, Some("removed"));

        table.set(added, "added");
        table.remove(removed);
        *table.edit(kept).expect("row") = "edited";
        table.roll_back();
        assert_eq!(
            table.iter().collect::<Vec<_>>(),
            [(kept, &"kept"), (removed, &"removed")]
        );
        assert!(!table.commit());
        assert_eq!(table.pending().count(), 0);

        *table.edit(kept).expect("row") = "first";
        assert!(table.commit());
        *table.edit(kept).expect("row") = "second";
        table.set(added, "added");
        table.remove(removed);
        assert!(table.commit());
        assert_eq!(
            table.pending().collect::<Vec<_>>(),
            [
                (kept, Some(&"second")),
                (added, Some(&"added")),
                (removed, None)
            ]
        );
        table.revert();
        assert_eq!(
            table.iter().collect::<Vec<_>>(),
            [(kept, &"kept"), (removed, &"removed")]
        );

        table.remove(kept);
        table.commit();
        table.confirm();
        table.revert();
        assert!(!table.contains(kept));
    }
}
