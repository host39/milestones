//! `sqlx` implementations of the repository traits (ports) defined in `milestones-core`.
//!
//! Add one module per aggregate, for example `widgets/sqlx_widget_repository.rs` exposing
//! `SqlxWidgetRepository`, and re-export it here. Map driver errors with
//! `DomainError::internal("database.<area>.<operation>.failed", error)`.

mod activity;
mod attachments;
mod audit;
mod backups;
mod changes;
mod dependencies;
mod fields;
mod goals;
mod jobs;
mod labels;
mod owner;
mod projects;
mod providers;
mod record;
mod search;
mod views;
mod work;
mod work_scope;

pub use crate::repositories::attachments::{
    ATTACHMENT_QUOTA_EXCEEDED, AttachmentState, PgAttachmentRepository, SqliteAttachmentRepository,
};
pub use crate::repositories::audit::{AuditEntry, PgAuditRepository};
pub use crate::repositories::backups::{
    Backup, BackupAttempt, PgBackupRepository, PreparedMerge, ReservedMerge, Snapshot,
};
pub use crate::repositories::changes::{
    ChangePage, PgChangeRepository, RecordChange, SqliteChangeRepository,
};
pub use crate::repositories::dependencies::{PgDependencyRepository, SqliteDependencyRepository};
pub use crate::repositories::fields::{PgFieldRepository, SqliteFieldRepository};
pub use crate::repositories::goals::{PgGoalRepository, SqliteGoalRepository};
pub use crate::repositories::jobs::{JobClaim, JobStatus, PgJobRepository};
pub use crate::repositories::labels::{PgLabelRepository, SqliteLabelRepository};
pub use crate::repositories::projects::{PgProjectRepository, SqliteProjectRepository};
pub use crate::repositories::providers::{
    PgProviderRepository, ProviderConnection, ProviderMetadata,
};
pub use crate::repositories::search::{PgSearchRepository, SqliteSearchRepository};
pub use crate::repositories::views::{PgViewRepository, SqliteViewRepository};
pub use crate::repositories::work::{PgWorkRepository, SqliteWorkRepository};
