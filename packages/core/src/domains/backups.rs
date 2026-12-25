use uuid::{Uuid, Variant, Version};

use crate::{DomainError, DomainResult};

/// Account archives count every exported row, including history and attachment metadata.
pub const MAX_BACKUP_ROWS: usize = 100_000;
pub const MAX_BACKUP_ATTACHMENTS: usize = 256;
/// Uncompressed planning JSON, including formatting and timestamp expansion.
pub const MAX_BACKUP_DATA_BYTES: usize = 64 * 1024 * 1024;

/// An explicit project set never means "all", even if no project remains live.
pub struct BackupProjects(Vec<Uuid>);

impl BackupProjects {
    pub const MAX: usize = 100;

    pub fn new(mut projects: Vec<Uuid>) -> DomainResult<Self> {
        if !(1..=Self::MAX).contains(&projects.len()) {
            return Err(Self::invalid());
        }
        projects.sort_unstable();
        if projects.windows(2).any(|pair| pair[0] == pair[1])
            || projects.iter().any(|id| {
                id.get_variant() != Variant::RFC4122 || id.get_version() != Some(Version::SortRand)
            })
        {
            return Err(Self::invalid());
        }
        Ok(Self(projects))
    }

    fn invalid() -> DomainError {
        DomainError::validation("Choose 1 to 100 different projects.").with_field("projectIds")
    }

    pub fn ids(&self) -> &[Uuid] {
        &self.0
    }
}

mod merge;
pub use crate::domains::backups::merge::{
    BackupEvent, BackupField, BackupRank, BackupTombstone, BackupWipLimit, MergeDraft, MergePlan,
};
