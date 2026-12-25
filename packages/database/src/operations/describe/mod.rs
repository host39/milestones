//! Registry of application tables and what the `readonly` role may read from them.
//!
//! Register each table as domains are added so readonly grants stay in sync. `migrate` revokes
//! `SELECT` on every table, then grants it back only for tables listed here.

/// A column the readonly role must not read, with the reason (for example a secret or token).
#[derive(Clone, Copy, Debug)]
pub struct OmittedColumn {
    pub name: &'static str,
    pub reason: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct TableDoc {
    pub name: &'static str,
    pub summary: &'static str,
    pub omitted_columns: &'static [OmittedColumn],
}

pub const SCHEMA_OVERVIEW: &str = "Planning items, attachments, labels, assignments and dependencies have globally unique records and a single owner.";

pub const SCHEMA_TABLES: &[TableDoc] = &[
    TableDoc {
        name: "mcp_connections",
        summary: "Private AI app authorization",
        omitted_columns: &[
            OmittedColumn {
                name: "expires_at",
                reason: "Private connection expiry",
            },
            OmittedColumn {
                name: "token_id",
                reason: "Private token identifier",
            },
            OmittedColumn {
                name: "owner_id",
                reason: "Private connection owner",
            },
            OmittedColumn {
                name: "disconnected",
                reason: "Private connection state",
            },
            OmittedColumn {
                name: "allow_destructive",
                reason: "Private assigned permissions",
            },
            OmittedColumn {
                name: "project_ids",
                reason: "Private assigned projects",
            },
        ],
    },
    TableDoc {
        name: "ai_providers",
        summary: "Private owner provider settings",
        omitted_columns: &[
            OmittedColumn {
                name: "owner_id",
                reason: "Private provider owner",
            },
            OmittedColumn {
                name: "model",
                reason: "Private model",
            },
            OmittedColumn {
                name: "base_url",
                reason: "Private service address",
            },
            OmittedColumn {
                name: "sealed_key",
                reason: "Encrypted API credentials",
            },
        ],
    },
    TableDoc {
        name: "security_audit",
        summary: "Administrator-only security event history",
        omitted_columns: &[
            OmittedColumn {
                name: "occurred_at",
                reason: "Private audit timestamp",
            },
            OmittedColumn {
                name: "actor_id",
                reason: "Private audit actor",
            },
            OmittedColumn {
                name: "peer_address",
                reason: "Private transport address",
            },
            OmittedColumn {
                name: "event_type",
                reason: "Private security event",
            },
            OmittedColumn {
                name: "outcome",
                reason: "Private security outcome",
            },
        ],
    },
    TableDoc {
        name: "backup_exports",
        summary: "Owner export queue and current archive",
        omitted_columns: &[
            OmittedColumn {
                name: "request_event",
                reason: "Private audit reference",
            },
            OmittedColumn {
                name: "artifact",
                reason: "Private storage identifier",
            },
        ],
    },
    TableDoc {
        name: "retired_archives",
        summary: "Files awaiting removal after retirement",
        omitted_columns: &[OmittedColumn {
            name: "artifact",
            reason: "Private storage identifier",
        }],
    },
    TableDoc {
        name: "scheduled_jobs",
        summary: "Background schedules, latest attempt and sanitized failure codes",
        omitted_columns: &[],
    },
    TableDoc {
        name: "records",
        summary: "Planning identities, owners, revisions and deletion markers",
        omitted_columns: &[],
    },
    TableDoc {
        name: "owner_changes",
        summary: "Per-owner cursor for committed planning changes",
        omitted_columns: &[],
    },
    TableDoc {
        name: "record_changes",
        summary: "Latest committed sequence per planning record, including deletions",
        omitted_columns: &[],
    },
    TableDoc {
        name: "search_documents",
        summary: "Normalized search terms for planning fields and label names",
        omitted_columns: &[],
    },
    TableDoc {
        name: "goals",
        summary: "Ongoing goals in manual order",
        omitted_columns: &[],
    },
    TableDoc {
        name: "deleted_work_scope",
        summary: "Imported task and subtask paths for deleted activity only",
        omitted_columns: &[],
    },
    TableDoc {
        name: "record_activity",
        summary: "Goal and project revisions, user actors, timestamps and changed field flags",
        omitted_columns: &[],
    },
    TableDoc {
        name: "projects",
        summary: "Project plans, optional goals and archive state",
        omitted_columns: &[],
    },
    TableDoc {
        name: "project_fields",
        summary: "Typed custom field definitions in project order",
        omitted_columns: &[],
    },
    TableDoc {
        name: "project_field_options",
        summary: "Ordered choices for single-select project fields",
        omitted_columns: &[],
    },
    TableDoc {
        name: "project_field_iterations",
        summary: "Append-only iteration calendars with inclusive civil dates",
        omitted_columns: &[],
    },
    TableDoc {
        name: "project_views",
        summary: "Ordered saved task views for each project",
        omitted_columns: &[],
    },
    TableDoc {
        name: "work_items",
        summary: "Project tasks and their single level of subtasks",
        omitted_columns: &[],
    },
    TableDoc {
        name: "work_links",
        summary: "Ordered external app references on tasks and subtasks",
        omitted_columns: &[
            OmittedColumn {
                name: "server",
                reason: "Private peer address",
            },
            OmittedColumn {
                name: "remote_id",
                reason: "Private peer record identity",
            },
            OmittedColumn {
                name: "taskies_sync_at",
                reason: "Private peer sync timestamp",
            },
        ],
    },
    TableDoc {
        name: "task_field_values",
        summary: "Scalar values on top-level tasks for project-defined fields",
        omitted_columns: &[],
    },
    TableDoc {
        name: "view_visible_fields",
        summary: "Custom fields shown on saved Tables and Boards",
        omitted_columns: &[],
    },
    TableDoc {
        name: "board_wip_limits",
        summary: "Per-view warning limits for configured Board columns",
        omitted_columns: &[],
    },
    TableDoc {
        name: "view_task_order",
        summary: "Manual task positions within a saved project view",
        omitted_columns: &[],
    },
    TableDoc {
        name: "attachment_storage",
        summary: "Installation identity for local file storage",
        omitted_columns: &[OmittedColumn {
            name: "root_id",
            reason: "Private storage root marker",
        }],
    },
    TableDoc {
        name: "attachment_uploads",
        summary: "Reserved file bytes for unfinished uploads",
        omitted_columns: &[OmittedColumn {
            name: "file_id",
            reason: "Private pending file key",
        }],
    },
    TableDoc {
        name: "attachments",
        summary: "File metadata for goals, tasks and subtasks",
        omitted_columns: &[OmittedColumn {
            name: "file_id",
            reason: "Private attachment storage key",
        }],
    },
    TableDoc {
        name: "labels",
        summary: "Shared and project-specific labels",
        omitted_columns: &[OmittedColumn {
            name: "label_links",
            reason: "Private peer addresses and label identities",
        }],
    },
    TableDoc {
        name: "label_assignments",
        summary: "Label links to tasks and subtasks, including removed links",
        omitted_columns: &[],
    },
    TableDoc {
        name: "dependencies",
        summary: "Directed dependencies between projects, tasks and subtasks",
        omitted_columns: &[],
    },
];
