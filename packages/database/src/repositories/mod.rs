//! `sqlx` implementations of the repository traits (ports) defined in `milestones-core`.
//!
//! Add one module per aggregate, for example `widgets/sqlx_widget_repository.rs` exposing
//! `SqlxWidgetRepository`, and re-export it here. Map driver errors with
//! `DomainError::internal("database.<area>.<operation>.failed", error)`.

mod attachments;
mod goals;
mod projects;
mod record;
mod work;

pub use crate::repositories::attachments::{PgAttachmentRepository, SqliteAttachmentRepository};
pub use crate::repositories::goals::{PgGoalRepository, SqliteGoalRepository};
pub use crate::repositories::projects::{PgProjectRepository, SqliteProjectRepository};
pub use crate::repositories::work::{PgWorkRepository, SqliteWorkRepository};
