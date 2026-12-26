# Data on the Server

What a Milestones server stores, field by field, and what [end-to-end encryption](./encryption.md) covers. This page follows the schema and the code as of December 2026. Accounts, sessions and keys are in [RSAuth's page](https://github.com/atb00ker/rsauth/blob/main/docs/server-data.md).

Encryption is a switch for the whole account and off by default. An encrypted account has no rows in the planning tables. Everything is in `sealed_records`, and database triggers refuse readable rows.

## Fields

| Data | Fields | Encryption off | Encryption on |
| --- | --- | --- | --- |
| Goals | Title, description, icon, color, order | Readable | Encrypted |
| Projects | Title, short description, readme, icon, color, dates, status, archived, goal | Readable | Encrypted |
| Tasks and subtasks | Title, description, status, priority, dates, estimate, tracked minutes, order, project, parent | Readable | Encrypted |
| Fields, options, iterations and values | Names, descriptions, units, colors, dates, all values | Readable | Encrypted |
| Views and boards | Title, layout, filters, sorting, columns, limits, order of tasks | Readable | Encrypted |
| Labels and dependencies | Name, description, color, links, what they are attached to | Readable | Encrypted |
| Comments and status updates | Text, author, state, dates | Readable | Encrypted |
| Assignees | Who works on a task | Readable | Encrypted |
| Activity | Which fields changed, who, when. Never the old or new content | Readable | Encrypted |
| Progress | Open and done tasks of each project and day | Readable | Encrypted |
| Attachments | File name, type, size | Readable | Name and type encrypted |
| Attached files | Their bytes, in the attachment folder | Readable | Encrypted, each with a key of its own |
| Ask AI | Question and answer in `assistant_replies` | Readable | Encrypted |
| Notifications | Who did what to which task, read or not. No text | Readable | Not stored. The device finds them in the records |
| Notification choices, muted projects | On or off | Readable | Encrypted. A row from before stays |
| Links with Taskies | Server address, linked id, recurrence summary, time entries | Readable | Links encrypted. The server does not sync them |
| Search index | Words of titles, descriptions and labels | Readable | Deleted. The device searches |

## Fields That Are Never Encrypted

| Field | Why the server needs it | What it tells |
| --- | --- | --- |
| `sealed_records.kind` | Decides what an editor may change | How many tasks, comments, labels, activities and so on there are |
| `sealed_records.removed` | Lets sharing end once all live records have moved out | Which rows now carry a removal marker |
| `id`, `version`, `seq`, `kid`, size | Sync, conflicts and replaced keys | When something changes, and about how long it is |
| `file_id` and `sealed_files` | Checks access and storage limits, removes unused files | Number, size and upload time of files, and which attachment has which |
| `sealed_spaces` | A shared goal or project has a key of its own | Its random id, whether it is a goal or a project, and which goal it belongs to |
| `sealed_members` | Decides who may read and write | Who shares with whom, the role, when they accepted, and the name that the owner typed (`invited_as`) |
| `notification_settings`, `notifications` | Left from before encryption | Three choices about notifications, and ids of notifications about projects of others until they expire |
| `mcp_settings` | Turns `/mcp` on or off | Whether it was on, and ids of selected projects |
| `mcp_actions` | Shows what an AI app changed | Name of the tool, id of the record, time and outcome, up to `AUDIT_RETENTION_DAYS` |
| `security_audit` | Shows exports and restores to administrators | Account, IP address, time and outcome, up to `AUDIT_RETENTION_DAYS` |

One sealed `inbox` record holds what was read, so its version changes when a person reads notifications.

## Where End-to-End Encryption Does Not Apply

| Case | Why |
| --- | --- |
| Questions to the assistant | The device builds the summary and sends it with the question. The server passes both to the AI provider and does not store them. Both can read them |
| Hosted AI apps (`/mcp`) | They read through the server, which refuses them. [A program on the person's computer](./mcp.md#ai-clients-on-your-computer) has the same tools |
| The link with Taskies | One program would need the keys of both apps |
| Sharing with somebody without encryption | That person has no key |
| Backups that the server writes | It cannot read the data. The device writes them |
| AI provider and its key | They belong to the operator and are in a file on the server, not in the database |
| Sign-in and administration | The server does these before anybody unlocks |

## Leftovers and Copies

Turning encryption on replaces the account’s planning rows in one PostgreSQL transaction. That transaction clears activity, search documents, earlier assistant answers, and AI app undo data. It retires plaintext attachment and stored export entries so their download URLs stop working. The underlying files can remain on disk until attachment reconciliation and the backup worker remove them. Attachment reconciliation runs every five minutes during normal operation. Cleanup failures are retried.

- Tool names and record ids in `mcp_actions` stay until they expire. The undo data, which has content, is removed.
- What a person wrote in a project of somebody else belongs to that project and stays there.
- Database and volume backups from before stay readable until they are deleted. The same holds for write-ahead logs and unused space in PostgreSQL.
- The request log has the method, path, status and duration of each request, never a body or query.

## Differences From the Design

Found while writing this page and not changed.

1. [What the server still sees](./encryption.md#what-the-server-still-sees) leaves out `mcp_actions`, `mcp_settings` and `notification_settings`. Rows from before encryption stay there, readable.
2. The encryption page does not say that backups of the server from before encryption stay readable.
3. The table `ai_providers` can hold a model, an address and a sealed key for each person. No code reads or writes it, because the provider comes from the operator's file.
4. `invited_as` keeps what the owner typed, also after the invitation was accepted.
