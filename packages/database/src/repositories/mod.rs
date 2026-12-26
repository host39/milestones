//! `sqlx` implementations of the repository traits (ports) defined in `milestones-core`.
//!
//! Add one module per aggregate, for example `widgets/sqlx_widget_repository.rs` exposing
//! `SqlxWidgetRepository`, and re-export it here. Map driver errors with
//! `DomainError::internal("database.<area>.<operation>.failed", error)`.

mod activity;
mod assistant_replies;
mod attachments;
mod audit;
mod backups;
mod changes;
mod dependencies;
mod fields;
mod filter;
mod goals;
mod jobs;
mod labels;
mod mcp;
mod notifications;
mod owner;
mod projects;
mod read;
mod record;
mod sealed;
mod search;
mod sharing;
mod status_updates;
mod taskies;
mod undo;
mod views;
mod work;
mod work_scope;

pub use crate::repositories::assistant_replies::PgAssistantReplies;
pub use crate::repositories::attachments::{
    ATTACHMENT_QUOTA_EXCEEDED, AttachmentState, PgAttachmentRepository,
};
pub use crate::repositories::audit::{AuditEntry, PgAuditRepository};
pub use crate::repositories::backups::{
    Backup, BackupAttempt, BackupFailure, PgBackupRepository, PreparedMerge, ReservedMerge,
    Snapshot,
};
pub use crate::repositories::changes::{ChangePage, PgChangeRepository, RecordChange};
pub use crate::repositories::dependencies::PgDependencyRepository;
pub use crate::repositories::fields::PgFieldRepository;
pub use crate::repositories::goals::PgGoalRepository;
pub use crate::repositories::jobs::{JobClaim, JobStatus, PgJobRepository};
pub use crate::repositories::labels::PgLabelRepository;
pub use crate::repositories::mcp::{MCP_UNDO_FIELD, PgMcpRepository};
pub use crate::repositories::notifications::PgNotificationRepository;
pub use crate::repositories::owner::{
    WriteSession, lock_credentials, with_mcp_write, with_write_session,
};
pub use crate::repositories::projects::PgProjectRepository;
pub use crate::repositories::sealed::{
    KeyWriteGuard, KeyWrites, PgSealedRepository, PgVaultCleanup,
};
pub use crate::repositories::search::PgSearchRepository;
pub use crate::repositories::sharing::PgShareRepository;
pub use crate::repositories::status_updates::PgStatusUpdateRepository;
pub use crate::repositories::taskies::PgTaskiesPull;
pub use crate::repositories::views::PgViewRepository;
pub use crate::repositories::work::PgWorkRepository;
