use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::Offset;
use milestones_core::{
    AssistantReply, Dependency, DomainError, DomainResult, Edit, Goal, Invitation, Label,
    LabelAssignment, PaginatedResult, PaginationOptions, Record, StatusUpdate, stale,
};
use milestones_middleware::Person;
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::rows::{
    AttachmentRow, Comment, Event, FieldRow, Inbox, ProgressRow, ProjectRow, ViewRow, WorkRow,
};
use crate::search::Index;
use crate::spaces::{Move, Space};
use crate::table::Table;

/// A record that has to be uploaded, or removed when it has no content.
#[derive(Debug)]
pub struct Change {
    pub kind: &'static str,
    pub id: Uuid,
    pub content: Option<Vec<u8>>,
}

macro_rules! tables {
    ($($table:ident: $row:ty = $kind:literal,)+) => {
        #[derive(Default)]
        pub(crate) struct Data {
            pub hosted: bool,
            pub spaces: Vec<Space>,
            pub moves: Vec<Move>,
            pub invitations: Vec<Invitation>,
            pub known: BTreeMap<Uuid, Person>,
            $(pub $table: Table<$row>,)+
            /// Moves with every write and every change from another device.
            pub cursor: i64,
            /// Accounts by username in lower case.
            pub people: BTreeMap<String, Uuid>,
            pub index: Index,
            /// Keys of uploaded files whose attachments do not exist yet.
            pub files: BTreeMap<Uuid, String>,
        }

        impl Data {
            fn commit(&mut self) {
                self.note_progress();
                let mut changed = false;
                $(changed |= self.$table.commit();)+
                self.cursor += i64::from(changed);
            }

            fn roll_back(&mut self) {
                $(self.$table.roll_back();)+
            }

            fn confirm(&mut self) {
                self.moves.clear();
                $(self.$table.confirm();)+
            }

            fn revert(&mut self) {
                self.moves.clear();
                $(self.$table.revert();)+
                self.index.clear();
                self.cursor += 1;
            }

            fn pending(&self) -> DomainResult<Vec<Change>> {
                let mut changes = Vec::new();
                $(for (id, row) in self.$table.pending() {
                    if !self.is_changed($kind, id) {
                        continue;
                    }
                    changes.push(Change {
                        kind: $kind,
                        id,
                        content: row.map(write_row).transpose()?,
                    });
                })+
                Ok(changes)
            }

            /// The kind and ID of every row that has to be uploaded.
            pub fn changed(&self) -> Vec<(&'static str, Uuid)> {
                let mut rows = Vec::new();
                $(rows.extend(self.$table.pending().map(|(id, _)| ($kind, id)));)+
                rows.retain(|(kind, id)| self.is_changed(kind, *id));
                rows
            }

            pub fn ids(&self) -> Vec<(&'static str, Uuid)> {
                let mut rows = Vec::new();
                $(rows.extend(self.$table.iter().map(|(id, _)| ($kind, id)));)+
                rows
            }

            pub fn has(&self, kind: &str, id: Uuid) -> bool {
                match kind {
                    $($kind => self.$table.contains(id),)+
                    _ => false,
                }
            }

            pub fn row(&self, kind: &str, id: Uuid) -> DomainResult<Option<Vec<u8>>> {
                match kind {
                    $($kind => self.$table.get(id).map(write_row).transpose(),)+
                    _ => Ok(None),
                }
            }

            fn load(&mut self, kind: &str, id: Uuid, content: Option<&[u8]>) -> DomainResult<()> {
                match kind {
                    $($kind => self.$table.load(id, content.map(read_row).transpose()?),)+
                    other => return Err(DomainError::internal("device.record.kind", other.to_owned())),
                }
                if matches!(kind, "project" | "progress") {
                    self.apply_progress(id)?;
                }
                Ok(())
            }

            fn taken(&self, id: Uuid) -> bool {
                false $(|| self.$table.contains(id))+
            }
        }
    };
}

tables! {
    goals: Goal = "goal",
    projects: ProjectRow = "project",
    progress: ProgressRow = "progress",
    work: WorkRow = "work",
    work_links: crate::taskies::PrivateLinks = "work_links",
    fields: FieldRow = "field",
    views: ViewRow = "view",
    labels: Label = "label",
    assignments: LabelAssignment = "label_assignment",
    dependencies: Dependency = "dependency",
    attachments: AttachmentRow = "attachment",
    comments: Comment = "comment",
    updates: StatusUpdate = "status_update",
    events: Event = "activity",
    chats: AssistantReply = "chat",
    inboxes: Inbox = "inbox",
}

pub(crate) fn write_row(row: &impl Serialize) -> DomainResult<Vec<u8>> {
    serde_json::to_vec(row).map_err(|error| DomainError::internal("device.record.write", error))
}

fn read_row<T: DeserializeOwned>(content: &[u8]) -> DomainResult<T> {
    serde_json::from_slice(content)
        .map_err(|error| DomainError::internal("device.record.read", error))
}

impl Data {
    /// Splits off what the owner and the editors both change.
    fn note_progress(&mut self) {
        for id in self.projects.touched() {
            let progress = self.projects.get(id).map(ProjectRow::progress);
            match progress {
                Some(progress) if self.progress.get(id) != Some(&progress) => {
                    self.progress.set(id, progress);
                }
                Some(_) => {}
                None => self.progress.remove(id),
            }
        }
    }

    /// The two records of a project arrive in any order. Without the progress, the project is as
    /// its owner left it.
    fn apply_progress(&mut self, id: Uuid) -> DomainResult<()> {
        let Some(mut row) = self.projects.get(id).cloned() else {
            return Ok(());
        };
        if let Some(progress) = self.progress.get(id) {
            row.advance_to(*progress)?;
        }
        self.progress.load(id, Some(row.progress()));
        self.projects.load(id, Some(row));
        Ok(())
    }

    /// Whether a row that was written has to be uploaded. A project whose tasks changed has only
    /// new progress.
    fn is_changed(&self, kind: &str, id: Uuid) -> bool {
        kind != "project"
            || self.projects.differs(id, |before, now| {
                let mut before = before.clone();
                before.advance_to(now.progress()).is_ok() && before == *now
            })
    }

    pub fn require_new_id(&self, id: Uuid) -> DomainResult<()> {
        if self.taken(id) {
            return Err(DomainError::business_rule(
                "The record ID is already in use.",
                "DUPLICATE_ID",
            ));
        }
        Ok(())
    }
}

/// The decrypted records of one account.
#[derive(Clone, Default)]
pub struct Store(Arc<Mutex<Data>>);

impl Store {
    /// A hosted job can publish inherited access only for a confirmed project move.
    pub fn hosted() -> Self {
        Self(Arc::new(Mutex::new(Data {
            hosted: true,
            ..Data::default()
        })))
    }

    // A write that panicked was not committed: the next one starts by undoing it.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Data> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn read<T>(&self, read: impl FnOnce(&Data) -> T) -> T {
        read(&self.lock())
    }

    /// All of it or nothing.
    pub(crate) fn write<T>(
        &self,
        write: impl FnOnce(&mut Data) -> DomainResult<T>,
    ) -> DomainResult<T> {
        let mut data = self.lock();
        data.roll_back();
        let result = write(&mut data);
        match result {
            Ok(_) => data.commit(),
            Err(_) => data.roll_back(),
        }
        result
    }

    /// Everything that changed since the last upload.
    pub fn pending(&self) -> DomainResult<Vec<Change>> {
        self.read(Data::pending)
    }

    /// The server stored what `pending` returned.
    pub fn confirm(&self) {
        self.lock().confirm();
    }

    /// The server refused what `pending` returned: undo it.
    pub fn revert(&self) {
        self.lock().revert();
    }

    /// Who `assignee:<username>` can name.
    pub fn set_people(&self, people: impl IntoIterator<Item = (String, Uuid)>) {
        self.lock().people = people
            .into_iter()
            .map(|(name, id)| (name.to_lowercase(), id))
            .collect();
    }

    /// Takes records from the server. `None` removes one.
    pub fn load<'a>(
        &self,
        records: impl IntoIterator<Item = (&'a str, Uuid, Option<&'a [u8]>)>,
    ) -> DomainResult<()> {
        let mut data = self.lock();
        for (kind, id, content) in records {
            data.load(kind, id, content)?;
        }
        data.cursor += 1;
        Ok(())
    }
}

/// The precondition for a record that changes along with the one an edit names.
pub(crate) fn follow(edit: Edit, record: &Record) -> Edit {
    Edit {
        id: record.id(),
        expected_revision: record.revision(),
        ..edit
    }
}

/// The next revision of a record that changes along with another one.
pub(crate) fn advance(record: &Record, at: Timestamp) -> DomainResult<Record> {
    if record.is_deleted() {
        return Err(stale());
    }
    let revision = record.revision().checked_add(1).ok_or_else(stale)?;
    Record::restore(
        record.owner(),
        record.id(),
        record.created_at(),
        at.max(record.updated_at()),
        revision,
        None,
    )
}

/// The stored record is still the one that the edit started from.
pub(crate) fn require_current(current: &Record, edit: Edit, next: &Record) -> DomainResult<()> {
    if current.owner() != edit.owner
        || current.is_deleted()
        || current.revision() != edit.expected_revision
        || current.created_at() != next.created_at()
        || next.updated_at() != edit.following(current).at
    {
        return Err(stale());
    }
    Ok(())
}

pub(crate) fn is_live(record: &Record, owner: Uuid) -> bool {
    record.owner() == owner && !record.is_deleted()
}

pub(crate) fn page<T, U>(
    items: Vec<T>,
    page: PaginationOptions,
    read: impl FnMut(T) -> U,
) -> PaginatedResult<U> {
    PaginatedResult {
        total: items.len() as u64,
        items: items
            .into_iter()
            .skip(page.offset as usize)
            .take(page.limit as usize)
            .map(read)
            .collect(),
    }
}

pub(crate) fn today() -> Date {
    Offset::UTC
        .to_datetime(milestones_core::clock::now())
        .date()
}

/// The names whose flag is set.
pub(crate) fn changed<const N: usize>(fields: [(bool, &'static str); N]) -> Vec<&'static str> {
    fields
        .into_iter()
        .filter_map(|(changed, name)| changed.then_some(name))
        .collect()
}
