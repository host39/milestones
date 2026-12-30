use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant, Version};

use crate::{DomainError, DomainResult};

/// A precondition on one row. The owner scopes the data; the actor is who made the edit, which
/// differs when someone edits a project shared with them.
#[derive(Clone, Copy, Debug)]
pub struct Edit {
    pub owner: Uuid,
    pub actor: Uuid,
    pub id: Uuid,
    pub expected_revision: i64,
    pub at: Timestamp,
}

impl Edit {
    /// Keep a revision's time monotonic when another device's clock runs ahead.
    /// The caller's identity and revision precondition are unchanged.
    pub fn following(self, current: &Record) -> Self {
        Self {
            at: self.at.max(current.updated_at),
            ..self
        }
    }
}

/// Local record identity and lifecycle. Peer sync sequences belong to external links.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Record {
    id: Uuid,
    owner: Uuid,
    created_at: Timestamp,
    updated_at: Timestamp,
    revision: i64,
    deleted_at: Option<Timestamp>,
}

impl Record {
    pub fn new(owner: Uuid, client_id: Option<Uuid>, at: Timestamp) -> DomainResult<Self> {
        Self::restore(
            owner,
            client_id.unwrap_or_else(crate::clock::identifier),
            at,
            at,
            1,
            None,
        )
    }

    pub fn restore(
        owner: Uuid,
        id: Uuid,
        created_at: Timestamp,
        updated_at: Timestamp,
        revision: i64,
        deleted_at: Option<Timestamp>,
    ) -> DomainResult<Self> {
        if owner.is_nil() {
            return Err(DomainError::validation("An owner is required.").with_field("owner"));
        }
        if id.get_variant() != Variant::RFC4122 || id.get_version() != Some(Version::SortRand) {
            return Err(DomainError::validation("The record ID must be a UUIDv7.").with_field("id"));
        }
        if revision < 1 {
            return Err(
                DomainError::validation("The revision must be positive.").with_field("revision")
            );
        }
        // Deletion is the last update. A tombstone cannot be edited.
        if updated_at < created_at || deleted_at.is_some_and(|at| at != updated_at) {
            return Err(DomainError::validation(
                "The record timestamps are inconsistent.",
            ));
        }
        Ok(Self {
            id,
            owner,
            created_at,
            updated_at,
            revision,
            deleted_at,
        })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn owner(&self) -> Uuid {
        self.owner
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn revision(&self) -> i64 {
        self.revision
    }

    pub fn deleted_at(&self) -> Option<Timestamp> {
        self.deleted_at
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    pub(crate) fn require_live(&self, owner: Uuid) -> DomainResult<()> {
        if self.owner != owner {
            return Err(DomainError::forbidden(
                "The record belongs to another account.",
            ));
        }
        if self.is_deleted() {
            return Err(DomainError::business_rule(
                "The record has been deleted.",
                "RECORD_DELETED",
            ));
        }
        Ok(())
    }

    pub(crate) fn replace<T: PartialEq>(
        &mut self,
        edit: Edit,
        field: &mut T,
        next: T,
    ) -> DomainResult<()> {
        *self = self.checked(edit, *field != next)?;
        *field = next;
        Ok(())
    }

    /// A related private record changed, and its owning record needs a new revision.
    pub fn advance_revision(self, edit: Edit) -> DomainResult<Self> {
        self.checked(edit, true)
    }

    pub(crate) fn checked(self, edit: Edit, changed: bool) -> DomainResult<Self> {
        self.require_live(edit.owner)?;
        if self.id != edit.id || self.revision != edit.expected_revision {
            return Err(stale());
        }
        if !changed {
            return Ok(self);
        }
        let revision = self.revision.checked_add(1).ok_or_else(|| {
            DomainError::business_rule("The revision limit was reached.", "REVISION_LIMIT")
        })?;
        Ok(Self {
            updated_at: edit.following(&self).at,
            revision,
            ..self
        })
    }

    /// Derived changes share the target's namespace and have their own revision and clock floor.
    pub(crate) fn related(self, edit: Edit) -> DomainResult<Self> {
        self.checked(
            Edit {
                id: self.id,
                expected_revision: self.revision,
                ..edit
            },
            true,
        )
    }

    /// Preflight the whole cascade so an invalid descendant leaves the aggregate intact.
    pub(crate) fn delete<'a>(
        &mut self,
        edit: Edit,
        descendants: impl Iterator<Item = &'a mut Self>,
    ) -> DomainResult<()> {
        let next = self.checked(edit, true)?;
        let mut at = next.updated_at;
        let mut changes = Vec::new();
        for record in descendants {
            // A backup must never show a parent deleted before one of its children.
            at = at.max(record.updated_at);
            if !record.is_deleted() {
                let child = record.related(edit)?;
                changes.push((record, child));
            }
        }
        for (record, child) in changes {
            *record = Self {
                updated_at: at,
                deleted_at: Some(at),
                ..child
            };
        }
        *self = Self {
            updated_at: at,
            deleted_at: Some(at),
            ..next
        };
        Ok(())
    }
}

fn validate_precision(at: Timestamp) -> DomainResult<()> {
    if at.as_nanosecond() % 1_000 != 0 {
        return Err(DomainError::validation(
            "Use microsecond precision for stored timestamps.",
        ));
    }
    Ok(())
}

/// What a store checks before it adds a record.
pub fn validate_create(owner: Uuid, record: &Record, entity: &str) -> DomainResult<()> {
    if owner != record.owner() {
        return Err(DomainError::forbidden(format!(
            "The {entity} belongs to another account."
        )));
    }
    if record.is_deleted() || record.revision() != 1 || record.created_at() != record.updated_at() {
        return Err(DomainError::validation(format!(
            "A new {entity} must start at revision one and be active."
        )));
    }
    validate_precision(record.created_at())
}

/// What a store checks before it replaces a record by its next revision.
pub fn validate_save(edit: Edit, record: &Record, entity: &str) -> DomainResult<()> {
    if edit.owner != record.owner() {
        return Err(DomainError::forbidden(format!(
            "The {entity} belongs to another account."
        )));
    }
    if edit.id != record.id()
        || edit.expected_revision < 1
        || edit.expected_revision.checked_add(1) != Some(record.revision())
        || edit.at != record.updated_at()
    {
        return Err(DomainError::business_rule(
            format!("The {entity} does not match the requested edit."),
            "STALE_REVISION",
        ));
    }
    validate_precision(record.created_at())?;
    validate_precision(record.updated_at())
}

/// The record in the store is not the one the edit started from.
pub fn stale() -> DomainError {
    DomainError::business_rule(
        "The record has changed. Reload it before editing.",
        "STALE_REVISION",
    )
}

#[cfg(test)]
impl Record {
    pub(crate) fn sample() -> Self {
        Self::new(Uuid::from_u128(1), None, Timestamp::UNIX_EPOCH).expect("valid sample")
    }

    pub(crate) fn edit(&self) -> Edit {
        Edit {
            id: self.id,
            owner: self.owner,
            actor: self.owner,
            expected_revision: self.revision,
            at: self.updated_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_client_ids_and_rejects_invalid_records() -> DomainResult<()> {
        let id = crate::clock::identifier();
        let owner = Uuid::from_u128(7);
        let created = Timestamp::UNIX_EPOCH;
        let later = Timestamp::from_second(1).expect("valid second");
        let record = Record::new(owner, Some(id), created)?;
        assert_eq!(record.id(), id);
        assert_eq!(record.owner(), owner);
        assert_eq!(record.created_at(), created);
        assert_eq!(record.updated_at(), created);
        assert_eq!(record.revision(), 1);
        assert_eq!(record.deleted_at(), None);
        assert!(Record::new(owner, Some(Uuid::nil()), created).is_err());
        assert!(Record::new(Uuid::nil(), None, created).is_err());
        assert!(Record::restore(owner, owner, created, later, 1, None).is_err());
        assert!(Record::restore(owner, id, later, created, 1, None).is_err());
        assert!(Record::restore(owner, id, created, later, 0, None).is_err());
        assert!(Record::restore(owner, id, created, later, 2, Some(created)).is_err());
        let tombstone = Record::restore(owner, id, created, later, 3, Some(later))?;
        assert_eq!(tombstone.deleted_at(), Some(later));
        assert!(tombstone.checked(tombstone.edit(), true).is_err());
        Ok(())
    }

    #[test]
    fn a_maximum_revision_cannot_wrap() -> DomainResult<()> {
        let row = Record::sample();
        let record = Record::restore(
            row.owner(),
            row.id(),
            row.created_at(),
            row.updated_at(),
            i64::MAX,
            None,
        )?;
        assert_eq!(record.checked(record.edit(), false)?, record);
        assert!(record.checked(record.edit(), true).is_err());
        Ok(())
    }
}
