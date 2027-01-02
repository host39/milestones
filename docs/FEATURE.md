# Milestones Features

## Scope and Shared Rules

Milestones is a self-hosted workspace for personal planning. A goal is an ongoing aim, a project is a finishable outcome, a task belongs to a project, and a subtask is one immediate step under a task. Account owners control their own plans. When sharing is available, editors and viewers get limited access to another owner's work. Operators manage the installation and authorized administrators manage accounts.

The signed-in browser and installable web workspace use the same plan. Android signs into the selected server and lists the account's own goals and projects. The bundled desktop workspace and development sample also have local sample flows. Native release and live deployment coverage is tracked separately from the shared interface. Each account encrypts its planning records and files. Record revisions detect stale edits. Dates are inclusive calendar dates. A task or project may have either date, both dates or neither, and the end must be on or after the start.

## Feature Index

| ID | Outcome | Status | Applies to |
| --- | --- | --- | --- |
| [F-001](#f-001-sign-in-and-manage-sessions) | Sign in and manage sessions | Supported | Browser and Android account owners |
| [F-002](#f-002-change-who-can-open-planning-data) | Change who can open planning data | Supported | Account owners with an unlocked workspace |
| [F-003](#f-003-start-over-after-losing-access) | Start over after losing access | Supported | Account owners on an approved device |
| [F-004](#f-004-reconnect-safely-after-interruption) | Reconnect safely after interruption | Supported | Web workspace |
| [F-005](#f-005-manage-goals) | Manage goals | Supported | Goal owners |
| [F-006](#f-006-manage-and-complete-projects) | Manage and complete projects | Supported | Project owners |
| [F-007](#f-007-create-and-revise-tasks-and-subtasks) | Create and revise tasks and subtasks | Supported | Owners and eligible project editors |
| [F-008](#f-008-protect-concurrent-edits) | Protect concurrent edits | Supported | Planning API and clients |
| [F-009](#f-009-copy-a-project-or-move-a-task) | Copy a project or move a task | Supported | Workspace owners and permitted AI connections |
| [F-010](#f-010-navigate-home-and-compare-selections) | Navigate Home and compare selections | Supported | Signed-in workspace users |
| [F-011](#f-011-save-table-board-and-roadmap-views) | Save table, board and roadmap views | Supported | Workspace project owners and readers |
| [F-012](#f-012-filter-and-search-planning-records) | Filter and search planning records | Supported | Workspace and planning API |
| [F-013](#f-013-define-custom-fields-and-iterations) | Define custom fields and iterations | Supported | Workspace project owners and eligible editors for task values |
| [F-014](#f-014-label-work) | Label work | Supported | Owners, editors and shared viewers with role-dependent access |
| [F-015](#f-015-link-dependencies-and-review-warnings) | Link dependencies and review warnings | Supported | Planning workspace owners |
| [F-016](#f-016-add-and-retrieve-attachment-files) | Add and retrieve attachment files | Supported | Eligible workspace owners and editors for writes, readers of the parent for reads |
| [F-017](#f-017-review-activity) | Review activity | Supported | Authorized planning workspace users |
| [F-018](#f-018-personalize-and-install-the-workspace) | Personalize and install the workspace | Supported | Browser workspace and shared native interface |
| [F-019](#f-019-invite-change-and-remove-collaborators) | Invite, change and remove collaborators | Supported | Sharing-enabled web deployments and supported account operations |
| [F-020](#f-020-verify-contacts-and-protect-sharing-updates) | Verify contacts and protect sharing updates | Supported | Encrypted shared planning accounts |
| [F-021](#f-021-assign-work-and-compare-workloads) | Assign work and compare workloads | Supported | Sharing-enabled web workspace |
| [F-022](#f-022-discuss-tasks-and-get-notifications) | Discuss tasks and get notifications | Supported | Eligible editors and readers in shared plans |
| [F-023](#f-023-report-goal-and-project-health) | Report goal and project health | Supported | Owners and editors for posting, authorized readers for viewing |
| [F-024](#f-024-export-owned-planning-data) | Export owned planning data | Supported | Account owners with an unlocked workspace |
| [F-025](#f-025-preview-merge-or-replace-with-an-archive) | Preview, merge or replace with an archive | Supported | Account owners with an unlocked workspace |
| [F-026](#f-026-review-earlier-copies-after-an-installation-restore) | Review earlier copies after an installation restore | Supported | Browser account owners with a previously authenticated device copy, with restore notice on Android |
| [F-027](#f-027-ask-an-ai-provider-about-owned-work) | Ask an AI provider about owned work | Supported | Web users on installations with a configured provider |
| [F-028](#f-028-authorize-an-mcp-connector) | Authorize an MCP connector | Supported | Operator-enabled hosted MCP and local CLI |
| [F-029](#f-029-use-mcp-planning-tools-and-resources) | Use MCP planning tools and resources | Supported | Authorized hosted and local MCP clients |
| [F-030](#f-030-review-and-undo-ai-changes) | Review and undo AI changes | Supported | MCP-connected account owners and authorized clients |
| [F-031](#f-031-save-a-checked-backup-through-local-mcp) | Save a checked backup through local MCP | Supported | Opted-in local connector owners and whole-account grants |
| [F-032](#f-032-read-and-edit-a-selected-linked-taskies-task) | Read and edit a selected linked Taskies task | Supported | Authorized Taskies link and sync clients |
| [F-033](#f-033-link-a-habit-to-planned-work) | Link a habit to planned work | Supported | Web users with a configured Habits instance |
| [F-034](#f-034-synchronize-the-complete-taskies-workflow) | Synchronize the complete Taskies workflow | Required | People using Milestones and Taskies together |
| [F-035](#f-035-roll-over-recurring-taskies-work) | Roll over recurring Taskies work | Required | People planning repeating work linked to Taskies |
| [F-036](#f-036-restore-eligible-owned-goal-and-project-work-automatically) | Restore eligible owned goal and project work automatically | Required | Account owners after a confirmed installation restore |
| [F-037](#f-037-delegate-management-of-a-goal) | Delegate management of a goal | Required | Shared goal owners and delegated managers |
| [F-038](#f-038-transfer-a-project-between-owners) | Transfer a project between owners | Required | Managers of source and destination shared goals |
| [F-039](#f-039-grant-access-to-one-task) | Grant access to one task | Required | Owners in encrypted shared plans |

## Set Up and Protect an Account

### F-001 Sign in and manage sessions

**Supported** — Browser and Android account owners.

Sign in to the selected instance, complete the configured second factor, and open the account's plan. Sign-out or session expiry closes account data. Settings lists active sessions and lets the account owner end an unfamiliar session. On installations offering password recovery, verify a recovery email first, then use the sign-in recovery screen to obtain a link or code, set a new password, and sign in with the usual second factor. Android sends recovery to the instance's browser page. Password changes that need a second factor go through the web app; an OpenID Connect account changes its password with its provider. A successful password change can invalidate prior sessions and make a device unlock slot require another method before renewal. For first installation setup, the browser uses the operator's private setup token to register the first administrator; Android directs unfinished server setup to the web.

In browser Settings, eligible administrators can open Manage Accounts and browse in pages of 25. Approve pending registrations, confirm disabling active accounts and re-enable a disabled account. Disabling ends the account's active sessions. The administrator cannot manage their own account through this dialog. Protected operations use the provider's step-up check; denial leaves the target account unchanged. Android's Manage Accounts control opens the browser, where the administrator signs in and uses the same settings.

**Acceptance.** End a session from a second browser. When the first browser confirms expiry, it clears its current plan and requires sign-in. An approved administrator passes the provider's step-up check before changing someone else's account.

### F-002 Change who can open planning data

**Supported** — Account owners with an unlocked workspace.

With server access enabled, sign-in opens the encrypted vault automatically and an ordinary password reset preserves access while the server retains its copy. Enable End-to-End Encryption to move access to the owner's devices after saving a recovery key and another unlock method. Enabling replaces account and sharing keys and renews managed groups. New devices need an unlock method. A stale password slot after a reset can be replaced after opening the account with a different method. Giving the server access again from a trusted device leaves records in the same encrypted format. A device that can still open the account can repair the server-held copy if the server loses its configuration key.

**Acceptance.** After enabling device-only access, a user signs in on a fresh device and the plan stays locked until they supply a valid unlock method. The same owner can return to server-held access from their already trusted device.

### F-003 Start over after losing access

**Supported** — Account owners on an approved device.

With a recent sign-in, Start Over deletes the account's planning records and outgoing sharing and opens a fresh vault. Preserve an independently exported backup if the previous data will be needed. An admin restoring the server's configuration backup may restore server-held access. Device-only data requires an unlock method or an independent export.

**Acceptance.** Sign in recently, start over on an approved device, and see an empty workspace. Import a previously exported copy through F-025.

### F-004 Reconnect safely after interruption

**Supported** — Web workspace.

While a connection is down, previously verified planning can remain visible, but modifying controls stay locked. A failed reconnect leaves the retained snapshot. Verify the identity and current view before enabling draft or move controls again. When the server confirms authorization loss or the account changes, clear the previous view. A move already sent when the network drops must neither be aborted locally nor submitted again automatically. Browser freeze hides the planning surface until the resumed page verifies its session.

**Acceptance.** Lose connectivity while editing a task, then reconnect as a different account. The previous account's draft and item never appear in the new session.

## Organize Goals and Work

### F-005 Manage goals

**Supported** — Goal owners.

Create, rename, describe in Markdown, color, set an icon, order, and delete enduring goals. Show separate Open, In Progress and Completed counts for live unarchived projects. A goal has no date, completion status or percentage. Deleting a goal detaches its live projects, including archived ones, into No Goal in a single change. Goal attachments are removed with the goal and project work remains.

A goal gets its own encrypted space when it is created, even while private. Sharing it for the first time keeps its existing records.

**Acceptance.** Create a private goal and project. The server commits each new space and its records in one write. Delete the goal after adding an archived and an active project. Both projects keep their archive and work states and appear under No Goal.

### F-006 Manage and complete projects

**Supported** — Project owners.

A project belongs to one goal or No Goal. It has a name, short description, Markdown README, icon, color, optional start and end dates, and an archive state. New empty projects are Open; unfinished projects can be moved between Icebox and In Progress. A nonempty project completes automatically when all live top-level tasks are Done. Adding unfinished work or reopening a task changes a completed project to In Progress. Removing its final task returns it to Open. Archive is reversible and removes the project from goal counts. Deletion removes live tasks, subtasks and their dependent records together. Progress counts done and total top-level tasks. Weighted progress divides completed positive estimate points by all live positive top-level estimate points and is absent when none qualify.

A project has its own encryption key. Moving it to another goal changes inherited access and keeps its direct grants.

**Acceptance.** Finish two tasks estimated at 1 and 3 points in order. The first reports 1 of 2 and 25%; the second completes the project. Reopen one and the project resumes In Progress.

### F-007 Create and revise tasks and subtasks

**Supported** — Owners and eligible project editors.

Create tasks under a live project and leaf subtasks under a live task. A title is 1 to 160 characters after trimming. The task states are Todo, In Progress and Done; creation defaults to Todo unless explicitly set. Edit title, Markdown description, priority, dates, estimate in points, tracked minutes and order among siblings. Priorities are Low, Medium, High and Urgent, with Medium by default. Estimates permit fractions from 0 to 100,000. Tracked minutes are nonnegative whole numbers. For both, unset and zero are different. The task's status is independent of subtask completion. The parent reports how many live subtasks are done. Deleting a task cascades to its subtasks. A child under a subtask or a due date before its start is rejected. Dates are optional and valid years are 0001 through 9999.

**Acceptance.** Create an undated task with estimated points 0 and leave tracked minutes unset. Complete its only subtask. The task still appears open and its subtask counter reads 1 of 1.

### F-008 Protect concurrent edits

**Supported** — Planning API and clients.

Revisions and timestamps advance on changed records; an unchanged edit preserves them. Changes to child membership or completion advance the immediate parent's revision. Other child property edits advance only the child. A client may supply a UUIDv7 when creating records. Writes use the last strong, quoted ETag in If-Match; creating a task uses the project ETag and creating a subtask uses the parent task ETag. Missing, malformed and stale preconditions give HTTP 428, 400 and 412 respectively. Nested operations verify the live account, project and immediate parent. Deleted IDs remain reserved.

**Acceptance.** Complete a task after reading its project. Attempt to create another task with the archived project ETag and receive 412. Read the latest project and retry once; one task is created.

### F-009 Copy a project or move a task

**Supported** — Workspace owners and permitted AI connections.

Copy a project with its description, README, custom fields, views and labels. An optional work copy creates up to 1,200 new tasks and subtasks, subject to atomic change limits, without carrying dates or people. Moving a task between projects takes its subtasks, comments, files, dependencies and shared labels. Source-project labels and field values are removed. A change that gives new people access requests explicit confirmation. A failed atomic move or copy leaves the source and destination unchanged.

**Acceptance.** Copy a project with three tasks using the copy-work option. Its new tasks have independent IDs. Move a task with a shared label and a source-only field into another project. The shared label and subtasks follow it and the old field value is removed.

## View, Filter and Review the Plan

### F-010 Navigate Home and compare selections

**Supported** — Signed-in workspace users.

Home shows Goals, Tasks Due and Projects with independent ranges and a customizable section order. Finish a due task from Home and keep the current range. Use the goal and project tree or mobile goal picker to navigate. Ticking multiple goals or projects produces a combined project or task selection with table, board and roadmap layouts where applicable. Task dates surface overlapping work; undated work is still accessible. Shared selections can be scoped to a person. Hash links open the referenced goal, project view, task or selection against the current device's authorized workspace.

**Acceptance.** Select work from two projects with overlapping date ranges and one undated task. Compare the overlap on the roadmap and locate the undated task in the table.

### F-011 Save table, board and roadmap views

**Supported** — Workspace project owners and readers.

Create and edit saved project views with a chosen layout, filter, sorting, grouping and displayed fields where applicable. Table controls expose expandable subtasks, inline editing, visibility, column order and widths. Saving persists display choices; discarding resets the draft. Roadmap edits schedule dates and displays dated work. Board moves use the order of neighboring cards and the current revision, support Status, retained single-select and iteration lanes and the No Value lane. Some views, including filtered, sorted, archived and unsupported custom boards, remain read-only for drag moves. Stale gestures reload before a retest. Configure advisory work-in-progress limits by lane, including zero; blank removes the limit. Over-limit moves warn and can proceed. An unavailable limit does not make cards unusable.

**Acceptance.** Save two different column widths and reload the view. Both survive. Put a zero limit on a supported lane and move in a card; see the warning and the refreshed count without losing the card.

### F-012 Filter and search planning records

**Supported** — Workspace and planning API.

Search own goals, projects and tasks. The quick search opens with Control or Command K. Filters combine space-separated clauses with AND, comma-separated values with OR, and a leading minus to negate a whole clause. Quote names with spaces or commas. Allow 2,048 characters, 32 terms, up to 16 alternatives per term and 64 values total. Blank is equivalent to no expression. Unsupported or malformed clauses give HTTP 400. Match exact case-sensitive goal titles, presence of goals or dates, open or done state and status. Projects interpret due as end date. Relative dates such as `@today+7d` use the UTC calendar day. A filtered total is independent of page size and offset. Task filters treat inaccessible goals as absent. The task syntax accepts `status:todo,inprogress,done`, `is:open` or `is:done`, `priority:low,medium,high,urgent`, exact `label` and `goal` names, `assignee:<username>` and `assignee:@me`, `iteration:@current,@next,@previous`, `estimate`, `number.<field-uuid>`, `start`, `due` and `date.<field-uuid>`. The numeric and date comparisons accept equality and `<`, `<=`, `>` or `>=`. Relative dates accept an optional signed offset of up to 10,000 days within years 0001 through 9999. `has:` and `no:` accept `start`, `due`, `estimate`, `label`, `goal`, `assignee` and `date.<field-uuid>`. The project list also applies its archive, goal or unassigned selectors before filtering. The goal list accepts only the exact goal predicate.

**Acceptance.** Apply `goal:"Launch Plan" is:open due:<=@today+7d` to projects. The results use the chosen goal, Open or In Progress statuses, and the UTC date window. An unterminated quote fails validation.

### F-013 Define custom fields and iterations

**Supported** — Workspace project owners and eligible editors for task values.

Define Text, Number, Date, Single Select and Iteration fields. Text values support 4,096 characters and long view cells display the first 160 with an ellipsis. Number values must be finite; only Number takes an optional unit of 1 to 16 printable characters. Dates use years 0001 through 9999. A stored value must match its field type and reference a valid option or iteration when required. View values in configured table columns, cards and task panels. Owners review the field revision and affected task count before deleting a field; a changed count requires a fresh review. Converting Text to Single Select uses the reviewed task revisions and handles at most 1,024 stored values including deleted tasks. Matching retained strings share a choice, and private values from deleted tasks do not surface as live choices. Ambiguous choice names or a stale capture make the conversion fail atomically. Iterations have inclusive dates, 1–366 day durations, optional 0–365 day scheduled breaks, and up to 52 generated per batch. Explicit names allow 1–64 printable characters; dates cannot overlap or exceed 9999-12-31. Automatic scheduling extends the calendar from the current schedule; earlier retained iterations and their assignments remain available. A missing value is a separate case from a selected option or iteration. A stale field revision or mismatched option page is rejected and requires refresh. Keep an explicit empty display override distinct from inheriting the default fields.

**Acceptance.** Assign a task to a retained iteration, move it to No Value and reload. The task has no iteration. While an edit is open in another browser, change the field definition and verify the stale write is rejected.

### F-014 Label work

**Supported** — Owners, editors and shared viewers with role-dependent access.

Create account-wide and project-only labels with a name, RGB color and description. A task or subtask uses each eligible label once. Removing an assignment makes it available again. Deleting a label deletes its assignments. Deleting a project removes project labels and its own assignments without removing shared labels or assignments elsewhere. Viewers can see labels in use on the shared project; owners and editors can pick from available labels. Cross-project assignment of a project-only label fails.

**Acceptance.** Apply a shared label in two projects. Delete one project and verify the other assignment still appears. An unrelated project cannot apply a project-only label from the deleted project.

### F-015 Link dependencies and review warnings

**Supported** — Planning workspace owners.

Create and redirect a dependency from a blocker to a blocked live project, task or subtask, including across projects under the same owner. Reject self-links, duplicate live pairs and cycles. Removing either endpoint removes the affected edges in both directions. A task can be blocked without dates; scheduling warnings depend on the relevant dates. Edits use the current edge revision.

**Acceptance.** Link A to B and B to C and try linking C to A. The third edge is rejected and the original two remain live. Delete B and both edges disappear.

### F-016 Add and retrieve attachment files

**Supported** — Eligible workspace owners and editors for writes, readers of the parent for reads.

Attach files to a goal, task or subtask. Keep the original bytes, a pathless name, declared media type and size. Listing, downloading, renaming and deleting require a live authorized parent. Files count toward the owner quota. Upload reserves an encrypted file and a saved attachment binds it to the parent. Partial uploads do not appear as a live attachment. A disabled storage service gives HTTP 503. The service reconciles abandoned pending uploads and confirmed deletions at startup and every five minutes. Files follow an eligible task move and share access.

**Acceptance.** Upload a text file, rename it and download the same bytes under its new name. Delete its parent and verify the file is no longer readable.

### F-017 Review activity

**Supported** — Authorized planning workspace users.

Goal, project and task activity show changes newest first. Activity can identify the actor, time and fields affected. Keep readable rows visible when a different encrypted row is unavailable. Recent AI actions have their own audit and undo rules in F-030.

**Acceptance.** Change a task after adding a label and open its activity. The recent edit is listed above the earlier action. A single unreadable entry does not hide the earlier readable entry.

### F-018 Personalize and install the workspace

**Supported** — Browser workspace and shared native interface.

Select System, Light, Dark or High Contrast appearance and compact or comfortable spacing. The browser can install the web app where the platform supports installation. The shared UI adapts the goal picker, board swipes, task cards and date/detail sheets for narrow touch screens. Shift and question mark opens shortcuts. Control or Command J opens the Ask AI tab when available.

**Acceptance.** Set Comfortable and High Contrast, reload, and verify both settings. On a narrow screen, switch board lanes and edit a task through its detail sheet.

## Work With Other Accounts

### F-019 Invite, change and remove collaborators

**Supported** — Sharing-enabled web deployments and supported account operations.

The owner invites by username or verified email. A goal share covers its current and future projects, tasks and subtasks. A project share covers its tasks and subtasks. The recipient accepts or declines a pending invitation; until acceptance the server withholds the records. A viewer reads. An editor can create, edit, assign, complete and delete tasks/subtasks, add comments, status updates, labels and files, and delete their own comments. The owner also controls the goal or project, membership, views, fields and dependencies. Members can leave their own membership. The effective role is the highest live grant. Owners see direct and inherited grants separately. Revoke the goal membership to remove inherited access while preserving a separate project grant. Without access, the request returns 404. Limits are 20 invitations per account per 10 minutes, 32 pending invitations per recipient and 50 people per goal or project. Unknown invitees produce an account-not-found result. Unreadable encrypted invitation titles show a generic label.

**Acceptance.** Give a person viewer access through a goal and editor access directly on one project. Remove the goal membership. The person retains editor access to that project and can no longer find its siblings. Android, search, backups and AI have the narrower scope stated in F-010, F-024 and F-027.

### F-020 Verify contacts and protect sharing updates

**Supported** — Encrypted shared planning accounts.

An encrypted share uses its goal or project identity and verifies signed membership. For device-only access, reuse a previously code-verified contact key only with an exactly matching saved name. Review first contacts and changed names or keys, and compare codes over a separate channel. Membership and encrypted writes commit together. When someone is removed, new writes use the renewed key; already opened copies may remain with the former member. An authorized recipient who lets their server open their data may also permit that server to open the share. A project moved to a shared goal inherits its new audience, retains direct grants and prompts for newly granted access. A newly created or copied project inside a shared goal inherits access immediately. Changed server history requires reloading and reviewing before retry. An unverifiable shared cache is isolated without taking down healthy private or shared work.

**Acceptance.** Invite a verified contact under a changed display name. An unlocked device asks for review, and a canceled review grants no access. Remove an existing person and verify that person cannot read updates written afterward.

### F-021 Assign work and compare workloads

**Supported** — Sharing-enabled web workspace.

Replace the assignees on a task or subtask with up to ten current project members. Removal or leaving clears their assignments in that project. Filter by username, `@me`, assigned or unassigned, group a table or add board lanes by person, or select Assigned to Me on Home. Open tasks whose open subtasks are assigned to the caller are included. Workload divides estimated points across the remaining days and assigned people, counts overdue work in the current week, and uses a top-level task estimate for its subtasks. People controls stay hidden until another person joins.

**Acceptance.** Assign a subtask to a second member while keeping its task unassigned. The member finds the open parent through Assigned to Me. After leave, the assignment disappears.

### F-022 Discuss tasks and get notifications

**Supported** — Eligible editors and readers in shared plans.

Editors leave comments. The author may delete their own comment while they have edit access, and the owner may delete any comment. Comments have no revision precondition. Mention a username with `@`; typing it suggests eligible people. The recipient hears about assignments by someone else, mentions in a comment or description, and comments on a task assigned to them. Notifications are newest first, read or unread, individually or all at once. Future events honor event preferences and muted projects. Remove access and notifications for those tasks cease appearing. Deleted tasks are excluded and notifications expire after 90 days. Invitations remain a separate pending action, surfaced where a user can respond.

**Acceptance.** Mention an editor on an accessible task and check that editor's inbox. Mark the event read, mute the project, then make another mention. The old event keeps its read state and the new one does not appear.

### F-023 Report goal and project health

**Supported** — Owners and editors for posting, authorized readers for viewing.

Publish On Track, At Risk, Off Track or Complete with an optional Markdown note of up to 2,000 characters, optional start and target dates. An author or the owner can change or remove the update. Display the latest status per available goal or project; prior updates remain inspectable. Status updates work for private and shared goals or projects.

**Acceptance.** An editor posts At Risk while a viewer is signed in. The viewer can read it and cannot change it. The owner can delete it.

## Back Up and Recover

### F-024 Export owned planning data

**Supported** — Account owners with an unlocked workspace.

Settings downloads a whole-account archive from the device. Attachments are optional and a password can protect the archive. Report omitted records and files; an incomplete or attachment-less export is merge-only. The archive preserves internal references and external IDs. Include goal files only in a complete account file export; selected-project exports omit them. Incoming shared work, comments, notifications and status updates are excluded. Sharing grants are separate from the exported planning records.

**Acceptance.** Download a whole-account ZIP without files. The summary identifies the omission and import preview gives merge without offering a valid replacement.

### F-025 Preview, merge or replace with an archive

**Supported** — Account owners with an unlocked workspace.

Preview archive contents and transfer conflicts before applying. A merge stops on IDs already in use by the destination account. A confirmed same-server transfer may reassign IDs owned by other accounts, keeping attachment, parent and Taskies references. Replace All Planning Data requires a complete whole-account archive with attachments. An accepted replacement ends outgoing goal and project grants and pending sent invitations, and keeps incoming grants or invitations. Retained goals and projects keep their groups and start a new record history. Records without a group begin in the account space. Staged operations verify access at commit. A failed import leaves the original records and outgoing sharing unchanged.

**Acceptance.** Replace with a complete backup that contains a previously shared project ID. The record opens privately after replacement; the former member cannot open it without a new invitation.

### F-026 Review earlier copies after an installation restore

**Supported** — Browser account owners with a previously authenticated device copy, with restore notice on Android.

When a device-only vault or sharing history goes backward, require operator confirmation and an unlock method for the restored vault. An earlier verified owned copy stays distinct from current records. Browser recovery can download one merge-only ZIP covering owned records, including authenticated owned goal and project spaces missing from the restored server. Exclude spaces owned by others, attachments, comments and status updates. Keep Server Version discards only the exact reviewed copies together after backup confirmation. Sign-out clears this browser's copies. Android can surface the notice; an earlier ZIP needs a browser that retained its own earlier copy. A failed or partial sync repair keeps the earlier verified checkpoint and isolates unreadable shared records.

**Acceptance.** Restore the server to before a goal existed and open a browser that verified the newer goal. The active plan follows the server. Download the earlier archive and find the missing goal there. If the saved copy changes before discard, the prior review cannot discard it.

## Use Assistants and External Apps

### F-027 Ask an AI provider about owned work

**Supported** — Web users on installations with a configured provider.

Hide Ask AI until a provider is set up. Show the destination and send a plain prompt only after confirmation. Send With Project, Goal or View adds the named scope explicitly; a saved view sends its saved definition even when a temporary filter is active. Sharing and the user's project exclusions restrict AI context. Draft task, task-edit, goal, project or filter suggestions can be edited and reviewed before applying through the regular revision-checked form. Credential and model errors have fixed messages. The wide-screen panel docks and restores focus when dismissed.

**Acceptance.** Exclude one project and open its view. Send a plain prompt and verify it contains no project material. Ask for a new task, edit the draft, cancel, and verify nothing was created.

### F-028 Authorize an MCP connector

**Supported** — Operator-enabled hosted MCP and local CLI.

The hosted Streamable HTTP endpoint is `/mcp` and requires operator access tokens plus an account grant. OAuth uses consent identifying the app, account and callback, recent sign-in, a one-use authorization code valid for 60 seconds with PKCE S256, HTTPS or loopback HTTP callbacks and no refresh token. A dedicated bearer token can also be created and is shown once. The default lifetime is 30 days or the installation's shorter maximum. Read is mandatory, write adds mutation, and destructive permission separately enables deletes and bulk updates. Grant all projects, including future projects, or 1 to 100 named projects. Private-to-Assistant projects and other owners' shares are outside scope. Pausing keeps connections; disconnect revokes a token for good. Hosted data access needs server-held keys, with a 32 MiB read ceiling and 30-second budget. Hosted requests reject browser origins, cap payloads at 2 MiB and limit each token to 120 per minute per process with 429 and Retry-After.

A local `milestones-mcp` stdio profile can log in to the account's canonical HTTPS address with a trusted public certificate and password sign-in without a second step. Supply a separate unlock secret or recovery key when needed. The user's secret store holds the key and session, with a user-only file option. Commands include `login`, `serve`, `access`, `changes`, `undo`, `lock`, `unlock` and `logout`. Lock forgets the key and an unproven vault change requires review. A failed sign-in preserves the previous working session.

**Acceptance.** Create a project-scoped read token and verify write tools and other projects are unavailable. Pause and resume the token, then revoke it. Revoking stays effective after another resume.

### F-029 Use MCP planning tools and resources

**Supported** — Authorized hosted and local MCP clients.

List or read goals, projects, tasks, open tasks, comments, files, labels, dependencies, schedule warnings, fields, iterations, views and Taskies links within the grant. Eligible writes create or change goals, projects, tasks/subtasks, comments, attachments, labels, dependencies, field values, views and Taskies links. Project copying and task moves follow F-009. Goals, new projects and account-wide labels need all-project access. Use the last read revision for writes. File transfers support up to 1 MiB plus installation limits; PNG, JPEG, GIF or WebP can return images, UTF-8 can return text, and other data is binary. Resources include current projects, goals, open tasks, blocked tasks, this week and overdue. Task resources include active authorized top-level tasks, use due date ordering with undated last, and paginate by offset. This week includes today and six more days UTC; overdue is before today UTC. A blocker must also be readable. Prompts include weekly status report and plan goal.

**Acceptance.** With a grant to one active project, read the weekly resource and verify it excludes an overdue task, a task due eight days from today and all work in other projects.

### F-030 Review and undo AI changes

**Supported** — MCP-connected account owners and authorized clients.

Audit records the tool, token, object and outcome before a write begins. An interrupted action may stay marked started. Owners review recent activity and undo supported changes even with MCP paused; clients can undo their own changes within permission. An undo respects later edits and refuses to remove newly protected additions such as files, comments or members. An undo of bulk task updates skips changed tasks and reports their count. Undoing a move does not restore lost source-project labels or custom values. Deletion, comments and files cannot be undone. Local connectors keep up to 500 actions; hosted retention is operator-configured.

**Acceptance.** Make an AI edit and then change the task by hand. Try undoing the AI change. The conflicting later value survives.

### F-031 Save a checked backup through local MCP

**Supported** — Opted-in local connector owners and whole-account grants.

Choose an absolute private directory in a terminal with `milestones-mcp backups --folder`; enter a backup password twice, or explicitly choose an unprotected archive. An eligible profile offers create and read backup metadata even with read-only access. A project list or Assistant exclusion removes both tools. Check the written file before reporting its filename and summary. Keep file bytes and folder path local. Report omitted files and records and label partial archives merge-only. Stop once the folder holds 20 backups. Turning access off or logging out removes permission and the saved password but keeps existing files. Hosted connectors have no backup tools.

**Acceptance.** Configure a private folder and opt in, then save a verified archive with a whole-account read-only profile. At 20 backups another attempt refuses without replacing existing files.

### F-032 Read and edit a selected linked Taskies task

**Supported** — Authorized Taskies link and sync clients.

Project, task and subtask link metadata use app, server and external ID. The selected-task sync accepts permitted title, notes, completion, schedule and priority edits, returning the accepted committed task in the acknowledgment with kind, ID, sequence, data and update time. This committed selected task stays outside the paged pull result. Use its sequence as the next base. If a response is lost or has no snapshot, read the selected task by ID before another write. Rejected edits produce no committed task. Taskies starts the sync, and Milestones does not receive a Taskies token as a scheduled server job.

**Acceptance.** Change a selected linked task's title and verify its acknowledgment contains the new title and sequence. Reject a stale edit without returning a false committed record.

### F-033 Link a habit to planned work

**Supported** — Web users with a configured Habits instance.

Link to a habit on the configured Habits server, show the available completion summary, provide a link to the source for details, and unlink without deleting the habit. Use only that server for lookups and summaries. Preserve Milestones work when the link is absent or unavailable.

**Acceptance.** Link Exercise to a configured habit and read its completion summary. Unlink it and verify both the original task and its habit remain.

## Approved Follow-up Outcomes

### F-034 Synchronize the complete Taskies workflow

**Required** — People using Milestones and Taskies together.

Link a whole project or one selected task or subtask to a chosen Taskies project. Whole-project linking carries its whole task list; selected-subtask linking preserves its original Milestones parent and leaves siblings untouched. Synchronize completion and time without double entry. Map a Markdown description to Taskies notes, completion to its `completedAt`, and the linked parent to `parentId` when both items are linked. Preserve Taskies recurrence, reminders, reminder mode, sections, timed date details and minute estimates through Milestones changes, and preserve the individual Taskies time entries. Keep Milestones estimate points independent of Taskies minutes and retain custom fields, iterations and dependencies on edits from Taskies. Preserve the original external link IDs and leave both copies usable after unlink. Carry link identity, peer sequence and cursor separately from local revisions. An undated item remains valid. Track the contract gaps described under Open Questions.

**Acceptance.** Link only Warm Up from Health → Physical Health → Exercise. Change it in Taskies; Exercise keeps its other children, and the bidirectional result updates exactly the selected subtask under its original parent.

### F-035 Roll over recurring Taskies work

**Required** — People planning repeating work linked to Taskies.

One accepted completion advances the next occurrence once, sets the last completion and increments the Milestones count. Replaying the same completion must leave all three values unchanged. Show the count and enable detailed history in Habits where linked. Preserve remote recurrence rules through Milestones edits.

**Acceptance.** Complete one weekly Exercise occurrence and replay the sync. The next date advances by one occurrence and the count increases exactly once.

### F-036 Restore eligible owned goal and project work automatically

**Required** — Account owners after a confirmed installation restore.

Replay eligible verified earlier owned goal and project changes when the restored state permits it. Keep records that require review outside the active workspace, and fall back to the export/discard outcome in F-026. Incoming shares remain outside this recovery. Current browser export covers missing owned spaces; automatic replay across them remains pending.

**Acceptance.** Restore to a snapshot before an owned project edit. Reconnect a device containing a verified eligible edit and find the edit in the restored plan after safe replay, without importing someone else's work.

### F-037 Delegate management of a goal

**Required** — Shared goal owners and delegated managers.

Owners can designate goal managers. Managers can invite and remove viewers or editors, change their roles and move projects between goals of the same owner when they manage both. The owner retains owner-only control, including changing manager status, deleting or renaming the goal. A manager cannot use delegated access to change the owner or reach unrelated goals.

**Acceptance.** A manager moves a project between two managed goals for one owner. Attempting the move into that owner's unmanaged goal fails without changing access.

### F-038 Transfer a project between owners

**Required** — Managers of source and destination shared goals.

A project can move between goals owned by different people when the actor manages both. The destination account takes ownership and the destination goal's audience gets inherited access; source-only inherited access ends. Account-specific labels, quotas, record ownership and files must resolve coherently, and review covers the destination audience. An issue proposes preserving the work without re-encrypting all its tasks.

**Acceptance.** Move a project from one owner's managed goal to another owner's managed goal. The original goal no longer exposes it, expected direct access remains, and the destination owner can open its tasks and files.

### F-039 Grant access to one task

**Required** — Owners in encrypted shared plans.

Add a direct audience for a task and its subtasks without expanding access to siblings. Direct grants follow the task on a move. Inherited access follows the new location, and former inherited recipients lose subsequent access unless another grant still covers them. The grant, placement and records change together. Shared ancestry that already uses goal and project levels needs a verified provider representation.

**Acceptance.** Invite someone to task A and move A to another project. The recipient can still open A and its subtasks, cannot open sibling B, and a source-only inherited member can no longer see updates to A.

## Open Questions

- F-019 to F-023 define sharing behavior available when sharing is enabled. Which deployments and releases should enable the v1 account-sharing controls after independent live-device acceptance?
- F-034 and F-035 need agreed mappings for dates, status, labels, recurrence ownership and retention, and the relationship between tracked minutes and Taskies time entries. What is the supported end-to-end rollout for device-only accounts?
- F-025 and F-039 still track putting newly restored groups directly into their final spaces and removing resealing when a fresh device has no prior record snapshot.
- F-037 to F-039 need provider and application agreement on the maximum inherited hierarchy, label handling when ownership changes and which grants survive a transfer.
- Which UI languages are in scope, and which packaged targets have completed real-device sign-in, sharing, restoration and offline acceptance?
