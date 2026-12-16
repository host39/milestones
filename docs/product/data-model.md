# Milestones Data Model

Milestones organizes personal planning as Goal → Project → Task → Subtask. The [product requirements](./requirements.md) describe how people use the hierarchy. This document records the core model and the proposed integration mapping. [Core model #4](https://github.com/host39/milestones/issues/4) · [Delivery plan](../delivery-plan.md#core-model-slices)

## Hierarchy and Progress

| Entity | Role and Rules |
| --- | --- |
| Goal | An ongoing aim, such as Health. Count open, in-progress and completed projects separately. Goals have no dates, completion state or progress bar. The production model has one owner per goal. Membership is later work in [#19](https://github.com/host39/milestones/issues/19). |
| Project | A finishable outcome, such as Physical Health. A project can belong to one goal or appear under No Goal. A new empty project is open by default. Users can move unfinished projects between Icebox and In Progress. A nonempty project completes when all its top-level tasks are done. New unfinished work or a reopened task moves a completed project to In Progress. Removing its final task returns a completed project to open. Project progress counts done and total top-level tasks. Optional estimate-weighted progress divides the completed points by the total points of live top-level tasks with positive estimates. Projects with no positive estimates have no weighted figure. |
| Task | Planned work in exactly one project, such as Exercise. Dates and tracked minutes are optional. A task's status is independent of the completion of its subtasks. |
| Subtask | A leaf step in exactly one task, such as Warm Up. A task reports done and total subtasks separately from project progress. Attempts to create a child under a subtask are rejected. |

The Rust core and the local web workspace implement the hierarchy and completion rules from [#24](https://github.com/host39/milestones/issues/24). The PostgreSQL API persists the hierarchy under the owner identified by RSAuth and exposes all three project counts, unweighted and weighted project progress, and immediate subtask progress. The web workspace displays plan, board and timeline views with sample data. [Core planning routes](../openapi.md#core-planning-routes)

## Planning Fields

The #4 metadata and schedule slice adds the following fields and validation to the Rust core. [Hierarchy source](../../packages/core/src/domains/hierarchy/)

| Entity | Fields in This Slice |
| --- | --- |
| Goal | Markdown description, icon, color and manual order. |
| Project | Short description, Markdown README, icon, color, optional start and end dates, and reversible archive state. Archived projects are excluded from goal counts. |
| Task and Subtask | Shared description, priority, optional start and due dates, optional estimate in points, optional tracked minutes and manual order among siblings. |

Schedules use inclusive calendar dates. Either bound can be blank and the two dates can be the same. An end or due date earlier than its start is invalid. Priority is Low, Medium, High or Urgent, with Medium as the default. Estimates express planned effort in points and accept fractional values from 0 through 100,000. Tracked minutes record elapsed work in nonnegative whole minutes. Unset and zero are distinct for both fields. The planned Taskies time-entry sync is a separate record mapping.

## Record Lifecycle

Each hierarchy record has an owner, a UUIDv7, creation and update instants, a positive revision and an optional deletion instant. The core can generate an ID or validate a client-supplied UUIDv7. Restoring metadata validates the same identity, time order and revision bounds.

Edits are scoped by owner and target ID and check the expected revision. An unchanged edit preserves the revision and timestamp. Adding or removing a child, or moving it across Done, advances the immediate parent's revision so its progress reflects the change. Ordinary child field edits only advance the edited record. The audit actor and peer sync sequence have separate responsibilities.

Deleting a project or task tombstones its live descendants after validating the full change. Deleted work is excluded from progress. Project archive is reversible and stays distinct from deletion. Deleting a goal detaches its live projects, including archived projects, in the same transaction as the tombstone. Each detached project advances its revision and keeps its archive state.

## Relationships and Attachments

Labels have an account owner and can be shared within that account or scoped to one project. Both repositories persist the name, RGB color and description. A project can list its own labels together with the owner's shared labels. Applying a label requires a live task or subtask in the matching owner and project scope.

A work item can have one live assignment for each label. Removing the assignment tombstones its record and frees the pair. Reassigning creates a new record with a new ID. Deleting a label tombstones its live assignments. Deleting a project also tombstones its project-scoped labels and work assignments. Shared labels and assignments in other projects remain available after that project deletion. Deleting tasks or subtasks tombstones the assignments on the affected work in the same transaction. If a dependent record cannot advance its timestamp or revision, the entire deletion rolls back.

A dependency points from a blocker to a blocked project, task or subtask. An owner can link items across projects. Creation and redirection resolve both live endpoint paths and reject self-links, duplicate pairs and cycles in the explicit graph. Dependency reads are scoped to the owner and list live edges in UUID order. Edits check the expected edge revision, and an unchanged edit preserves its record. Tombstoning an edge frees the pair for a new UUID and reserves the old UUID.

Deleting a project, task or subtask also tombstones live dependencies in either direction on the removed items and their descendants. The entire deletion rolls back if an affected edge cannot advance its timestamp or revision.

Task and subtask attachment metadata contains a pathless display name, declared media type and byte size. Reads and writes require a matching owner and live project, task or subtask path. Lists order attachments on one work item by UUID. Metadata edits advance only the attachment revision. Deleting a project, task or subtask tombstones its live attachments in the same transaction and preserves existing attachment tombstones.

With local storage enabled, the PostgreSQL API streams uploads to a private pending file and checks the live work path again when recording its metadata. Files are identified by owner and attachment ID. The API stores the original bytes and streams authorized downloads as binary attachments. Startup and five-minute reconciliation recover interrupted publication and remove abandoned pending files and files with confirmed tombstones. Unknown published files are retained. Goal attachments, S3-compatible storage, resumable uploads and per-user quotas remain in [#5](https://github.com/host39/milestones/issues/5). [Attachment storage configuration](../env.md#attachment-storage)

## Database Baseline

The planning schema has reversible PostgreSQL and SQLite migrations. A shared record table reserves UUIDv7 identifiers across goals, projects, tasks, subtasks, attachments, labels, label assignments, dependencies and their tombstones. The repositories represent owners by account UUID. In the running API the account UUID comes from the authenticated RSAuth session. Composite foreign keys enforce ownership, matching project parents, one level of subtasks, and typed work references from attachments and label assignments. Both schemas enforce typed, owner-matched dependency endpoints and use unique indexes for live dependency pairs and label assignments.

Both schemas keep positive revisions, signed UTC microsecond timestamps and the same calendar range from year 0001 through 9999. The PostgreSQL migration uses native UUID and DATE values. The SQLite migration uses strict tables, UUID bytes and canonical date strings with foreign keys enabled for the connection. The isolated integration tests exercise both schema families.

Both engines support owner-scoped goal creation, reading, editing and deletion through the goal service. The list orders goals by manual order and UUID, and excludes tombstones. A revision check guards each edit. Goal deletion rolls back if detaching a project would move its update time backward or exceed its revision limit.

The project service persists metadata and manual status changes, with pages across the account, under one goal or under No Goal. Project pages load metadata directly. Goal counts use live, unarchived projects and return separate totals for Open, In Progress and Completed. Linking a project checks that the goal is live in the same transaction that writes the project. Deleting a project tombstones its live tasks and subtasks atomically.

The work service persists tasks under live projects and subtasks under live top-level tasks. Reads and writes require the matching owner, project and immediate parent. Pages order siblings by manual order and UUID. Completion counts include only live children of that parent. Membership and completion changes update the immediate parent in the same transaction. A task deletion rolls back if a live subtask cannot advance its revision or timestamp.

PostgreSQL serializes dependency creation and redirection per owner with a transaction advisory lock and coordinates with hierarchy deletions through project row locks. SQLite starts these writes with a reserved writer transaction. Both repositories validate and write the dependency in the same transaction.

The application migration command targets PostgreSQL. Its current pre-1.0 baseline includes the installation identity used to bind attachment storage. Verify baseline changes on fresh disposable databases for both engines. An existing database with the old baseline checksum will reject the edited migration. SQLite supports isolated repository tests. Authenticated SQLite runtime depends on RSAuth support and remains in [#5](https://github.com/host39/milestones/issues/5).

## Model Work Remaining

| Area | Remaining Model and Verification |
| --- | --- |
| Identity, Revisions and Deletion | REST writes enforce revisions and persist tombstones. Track incremental delivery in [#5](https://github.com/host39/milestones/issues/5). Persist external link identities, peer revisions and Taskies-only fields for lossless round trips in [#14](https://github.com/host39/milestones/issues/14). |
| Project Views | Show progress and dependencies in project views. [Table #9](https://github.com/host39/milestones/issues/9) · [Kanban #11](https://github.com/host39/milestones/issues/11) · [Gantt #12](https://github.com/host39/milestones/issues/12) |
| Fields and Order | Persist view-specific order and defaults for new projects. Custom field values and iterations use the types in [#10](https://github.com/host39/milestones/issues/10). View and template behavior are tracked in [#9](https://github.com/host39/milestones/issues/9) and [#7](https://github.com/host39/milestones/issues/7). |
| Recurrence and Activity | Record next occurrence, last completion and total count for recurring work through [#26](https://github.com/host39/milestones/issues/26). Record item changes with actor, time and field changes for the activity timeline through [#31](https://github.com/host39/milestones/issues/31). |

## Proposed Taskies Field Mapping

Link a whole Milestones project to a Taskies project or send one task or subtask to the Taskies project the user chooses. Milestones keeps the goal and the original parent context, including when a selected subtask is linked on its own. The table uses field names from the current Taskies model. The shared contract is still tracked in [Taskies #148](https://github.com/host39/taskies/issues/148). Production sync implementation and round-trip verification are tracked in [Milestones #14](https://github.com/host39/milestones/issues/14). [Taskies task fields](https://github.com/host39/taskies/blob/main/packages/domain/src/model/task.rs)

| Milestones Data | Taskies Data and Round-Trip Requirements |
| --- | --- |
| Project name and task title | Map project `name` and task `title`. A whole-project link carries its tasks and subtasks. A selected item uses the chosen target project and retains the original Milestones parent through the link. |
| Task or subtask Markdown description | Map Taskies `notes`. Preserve content on a round trip. |
| Priority and labels | Map priority and linked label identities. Confirm enum and label-scope mappings in the contract. |
| Task start and due dates | Map `start` and `due`, keeping undated work valid. Preserve remote date details that Milestones calendar dates do not represent. Confirm calendar and timed value conversions in the contract. |
| Task completion and subtasks | Map completion to Taskies `completedAt` and parent links to `parentId` when the parent is linked. Keep the Milestones one-level constraint and parent context. Confirm how to represent statuses and parent combinations the two apps treat differently. |
| Recurrence and completion summaries | Preserve Taskies recurrence rules through edits. For work linked to a habit, Habits owns detailed completion history. For unlinked recurring work, Milestones keeps the last completion and total count from Taskies. A completion advances the next occurrence once. [Recurring work #26](https://github.com/host39/milestones/issues/26) |
| Tracked minutes and estimate | Keep Milestones estimate points independent of Taskies `estimateMinutes`. Preserve Taskies time entries as individual records in the `timeEntries` sync collection and retain Taskies minute estimates through Milestones edits. Confirm how the tracked-minutes summary relates to entries in the contract. |
| Fields used by one app | Preserve Taskies reminders, reminder mode and sections unchanged. Keep Milestones custom fields, iterations, dependencies and estimate points across Taskies edits. |

Projects, tasks and subtasks carry `links` as `{ app, server, id }` entries. Preserve those entries as received. Keep external project and task identities and the last synced revision in link state separate from planning fields. Taskies proposes a stable `milestones-<id>` for its copy of a Milestones record so multiple devices converge on the same identity. An unlink preserves data on both sides, and a stable task or subtask URL opens the Milestones item. [Milestones #14](https://github.com/host39/milestones/issues/14) · [Taskies #148](https://github.com/host39/taskies/issues/148)

The proposed integration reuses `POST /api/v1/sync`. Preserve the last peer `seq` for each record as the next push's `base` and track pull progress with the cursor. Keep peer sequence state distinct from the local entity revision. Verify last-writer-wins behavior, repeated delivery, tombstones and field preservation in both directions. Taskies devices run the link as authenticated clients and keep tokens on the device. The proposed contract requires Taskies end-to-end encryption to be off for the linked account. [Taskies sync protocol](https://github.com/host39/taskies/blob/main/docs/sync.md#post-apiv1sync) · [Taskies #148](https://github.com/host39/taskies/issues/148)
