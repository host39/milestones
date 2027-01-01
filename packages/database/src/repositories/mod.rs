//! PostgreSQL stores encrypted envelopes, public metadata, and operational state.

mod attachments;
mod audit;
mod changes;
mod jobs;
mod mcp;
mod owner;
mod sealed;

pub use crate::repositories::attachments::{
    ATTACHMENT_QUOTA_EXCEEDED, AttachmentState, PgAttachmentRepository,
};
pub use crate::repositories::audit::{AUDIT_PEER_FIELD, AuditEntry, PgAuditRepository};
pub use crate::repositories::changes::PgChangeRepository;
pub use crate::repositories::jobs::{JobClaim, JobStatus, PgJobRepository};
pub use crate::repositories::mcp::{MCP_UNDO_FIELD, PgMcpRepository};
pub use crate::repositories::owner::{WriteSession, with_mcp_write, with_write_session};
pub use crate::repositories::sealed::{
    INVITATION_HANDLE_FIELD, KeyWriteGuard, KeyWrites, PgSealedRepository, PgVaultCleanup,
    ReplacementLayout, SharingWrite, with_taskies_edit,
};
