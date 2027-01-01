# Connect an AI Client Over MCP

Milestones serves its tools at `POST /mcp` over Streamable HTTP. An AI client can read and manage goals, projects and tasks with them. MCP is off until the server and the account both turn it on.

The hosted connector opens data while **The server can open my data** is selected. It works on one account at a time and releases the key when the job finishes. A hosted job reads up to 32 MiB of sealed records and metadata and has a 30-second budget. Use a local connector if your account exceeds these limits or you select **Only my devices can open it**.

## Turn It On

1. The operator sets `AUTH_ACCESS_TOKENS=true` on the API and restarts it. In a [Compose deployment](./deployment-container.md), set it in the private environment file and recreate the API container.
2. For sign-in from the client, the operator also sets `WEB_ORIGIN` to the HTTPS origin of the web app.
3. The account owner connects a client in one of the two ways below.

### Sign In From the Client

Use this for clients that support OAuth, such as hosted connectors. Milestones must be reachable from the client.

1. Sign in to Milestones in the browser. If you signed in a while ago, sign out and in again, because connecting an app needs a recent sign-in.
2. In the client, add `https://<milestones-host>/mcp`. Leave the client ID and secret empty.
3. The client opens a Milestones page that names the app, the signed-in account, and the callback address. Check that they match the connection you started. Choose whether the app may change items, then allow it. If access is paused, the page also names the connections that will resume.

```sh
claude mcp add --transport http milestones https://<milestones-host>/mcp
```

- In Claude, choose **Add custom connector**, enter the full URL, and choose **OAuth** with **Automatic registration (DCR)**. [Claude connector guide](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp).
- In ChatGPT on the web, use **Add custom MCP server** in **Plugins**, enter the full URL, and choose **OAuth** with dynamic client registration. Your workspace needs permission to add custom MCP servers. [ChatGPT custom MCP server guide](https://developers.openai.com/api/docs/guides/custom-mcp-server).

The connection is a personal access token named after the client with `(MCP)` at the end. It lasts 30 days, or less if the server limits tokens to a shorter time, and then the client asks you to sign in again.

### Use a Personal Access Token

Use this for clients that accept a custom header.

1. Sign in through the API. Create a dedicated MCP token with `POST /api/v1/mcp/connections` using your recent bearer session. The response shows the token once in `data.token`. Generic RSAuth personal access tokens have no AI project grant. Reconnect any client that used one before.
2. In the client, add `https://<milestones-host>/mcp` as a Streamable HTTP server with the header `Authorization: Bearer <personal-access-token>`. Keep the token in the client's secret store.
3. If the account has paused its existing connections, resume them from **Connected AI Apps** when you want them to run again.

```json
{"name":"Planner","write":true,"allowDestructive":false,"projectIds":null,"expiresInDays":30}
```

```sh
claude mcp add --transport http milestones https://<milestones-host>/mcp --header "Authorization: Bearer <personal-access-token>"
```

For a self-hosted Open WebUI instance, open the admin **Settings**, select **Integrations**, then add an MCP connector under **Tools**. Enter the full URL, select **Bearer**, and enter only the token in the key field. Anyone allowed to use that connector makes requests with its stored token and Milestones grant. [Open WebUI MCP guide](https://docs.openwebui.com/features/tools/mcp).

## AI Clients on Your Computer

`milestones-mcp` is a program for clients that start a local MCP server over stdin and stdout. It opens your account and runs the tools on your computer. It works with both [key settings](./encryption.md).

### Install It on Linux

The package has one program that runs on any x86-64 distribution and needs nothing else installed.

1. Get `milestones-mcp-linux-x86_64.tar.gz` and its `.sha256` file from the [releases](https://github.com/host39/milestones/releases). Before the first release, sign in to GitHub, open the newest successful run on `main` of [Local AI connector](https://github.com/host39/milestones/actions/workflows/mcp.yml?query=branch%3Amain+is%3Asuccess), download the artifact and unzip it. GitHub keeps it for 90 days.
2. In the folder with both files, check the download and install the program for your user:

```sh
sha256sum --check milestones-mcp-linux-x86_64.tar.gz.sha256
tar -xzf milestones-mcp-linux-x86_64.tar.gz
install -D -m 755 milestones-mcp-linux-x86_64/milestones-mcp ~/.local/bin/milestones-mcp
~/.local/bin/milestones-mcp --version
```

If your shell does not find `milestones-mcp` afterwards, add `~/.local/bin` to your `PATH` or use the full path. To update, install the new package the same way and restart the AI client. You stay signed in. To remove it, run `milestones-mcp logout` and delete the program.

On other systems, build it with `cargo build --release -p milestones-mcp` in a checkout of this repository. The program is then in `target/release`. `make mcp` builds the Linux package.

### Sign In

```sh
milestones-mcp login --server https://<milestones-host> --write
```

Use the address you open Milestones at. A sign-in at another address of the same server is refused. Sign in with your username and password. If only your devices can open the account and the password cannot unlock it, enter your encryption passphrase when prompted or add `--recovery` to use the recovery key. The program then prints the settings for your AI client. The server needs a certificate from a public authority, such as Let's Encrypt. The program does not read the certificates that you added to your system. For Claude Code, the command is:

```sh
claude mcp add milestones -- ~/.local/bin/milestones-mcp serve
```

Without `--write`, clients can only read. `--destructive` adds the tools that delete, and `--project ID` limits them to one project and can be repeated.

Run `milestones-mcp access` to change the limits. Run `milestones-mcp changes` to review changes, and `milestones-mcp undo CHANGE-ID` to take back a change. Run `milestones-mcp logout` to end the session or `milestones-mcp lock` to forget the key.

Signing in again to the same account from the same profile saves the replacement session and then tries to end the previous session. A failed sign-in retains the working session.

**What the tools return goes to your AI client and the company behind it.** The local connector keeps its copy of the account key on your computer.

The session and the key are in the secret store of your system: Keychain, Credential Manager or Secret Service. Set `MILESTONES_MCP_STORE=file` on a computer without one, and they are in a file that only your user can read. The log of changes is in the data folder of your user, with the undo data encrypted. It keeps the last 500 changes.

The program refuses an unproven vault change. For an older private vault, run `milestones-mcp unlock --server-restored` only after the administrator confirms the restore.

The local connector requires password sign-in without a second sign-in step. The [decision record](./adr/007-ai-apps-and-taskies-for-encrypted-accounts.md) describes how the connectors and Taskies use the account’s key setting.

## What a Client Can Reach

| Setting | Effect |
| --- | --- |
| Token scope `read` | Required for every request |
| Token scope `write` | Adds the tools that create and change records |
| `projectIds` | Limits the connection to 1 to 100 projects. Null selects every project, including later ones |
| `allowDestructive` | Adds the tools that delete records or change many tasks at once |

Projects that are kept out of the Assistant stay out of MCP too. The hosted connector opens spaces owned by the account. Goals, new projects and shared labels need access to every project. Each connection keeps the projects and deletion permission it was given. Changing the defaults in **Connected AI Apps** applies to future OAuth connections.

Turn off **Let AI Apps Connect** and save to pause access while keeping the connections. Select **Disconnect** to revoke one or **Disconnect All** to revoke every AI connection. The API offers `DELETE /api/v1/mcp/connections/{id}` and `DELETE /api/v1/mcp/connections`. Revoked tokens stay unusable when access resumes or a new connection starts.

`list_labels` shows labels assigned to live work in the requested project.

`tools/list` returns only the tools the connection may use, with a schema for each one. Changes need the `revision` that the client last read, so a client cannot overwrite an edit it has not seen.

`get_goal` and `get_project` show who can open the item and whether anyone has a pending invitation. Comments show the author's display name and whether the author owns the project. Ask the owner before retrying `update_project` or `move_task` with `confirmSharing: true` when a move would give new people access.

A hosted connection with write access to every project can create or copy a project directly into a shared goal. The new project inherits the goal’s audience without a confirmation step.

A project moved by the hosted connector inherits the destination goal’s audience and keeps its direct grants. Confirm a move that gives new people access. If the connector cannot verify the current groups or their keys, complete the move on an unlocked device. Invite or remove people from Milestones on an unlocked device.

## Backups

To let a local AI client save backups on your computer, run `milestones-mcp backups --folder /absolute/private/folder` in a terminal. The program asks for a password twice and stores it in the system secret store. Keep the password somewhere safe. Use `--no-password` only if you want a file that anyone who can read it can open. The folder must be private to your user.

An opted-in profile offers `create_backup` and `get_backup` when its grant covers the whole account, including with read-only access. Both tools are unavailable if the profile has a project list or a project is kept out of the Assistant. Use **Settings** for a whole-account backup in that case.

The connector checks the written file before reporting success. The AI client receives the filename and summary. If records could not be read or attachments were omitted, the summary explains why the archive can merge but cannot replace the account. The folder and file content stay on your computer. If the connector cannot verify backup details saved by an earlier release, run the terminal command again with the same folder to re-enable backups.

The connector stops when the folder holds 20 backups. Review local backup attempts with `milestones-mcp changes`. Run `milestones-mcp backups --off` or sign out to remove permission and the saved password. Existing files stay in the folder.

Use **Settings** on a device with the account open when using a hosted connector or to import a backup. A partial backup can merge but cannot replace the account.

## Tools

| Area | Read | Write | Destructive |
| --- | --- | --- | --- |
| Goals | `list_goals`, `get_goal` | `create_goal`, `update_goal` | `delete_goal` |
| Projects | `list_projects`, `get_project` | `create_project`, `copy_project`, `update_project` | `delete_project` |
| Tasks and subtasks | `list_tasks`, `get_task`, `list_open_tasks`, `search` | `create_task`, `update_task`, `move_task` | `delete_task`, `update_tasks` |
| Comments and files | `list_comments`, `list_attachments`, `read_attachment` | `add_comment`, `add_attachment` | |
| Links to other apps | `list_taskies_links` | `link_task`, `unlink_task` | |
| Labels | `list_labels` | `create_label`, `assign_label`, `unassign_label` | `delete_label` |
| Dependencies | `list_dependencies`, `list_schedule_warnings` | `add_dependency`, `remove_dependency` | |
| Fields | `list_fields`, `list_iterations`, `get_field_value` | `set_field_value` | |
| Views | `list_views`, `run_view` | `create_view` | `delete_view` |
| Earlier changes | | `undo_change` | |

## Resources and prompts

Read `milestones://projects`, `milestones://projects/{projectId}` or `milestones://goals/{goalId}` for projects and goals. For an overview, use `resources/read` with one of these URIs.

| URI | Tasks returned |
| --- | --- |
| `milestones://open-tasks` | All unfinished tasks |
| `milestones://this-week` | Tasks due today or in the next six days, in UTC |
| `milestones://overdue` | Tasks due before today, in UTC |
| `milestones://blocked` | Tasks waiting on an unfinished project, task or subtask that this connection can also read |

These overviews cover unfinished top-level tasks in the account’s own active projects within the connection’s scope. A task can be blocked even without dates or a schedule conflict. A hidden or archived project contributes no tasks or blockers.

Results are ordered by due date, with undated tasks last. If `nextOffset` is a number, append it to the URI as in `milestones://blocked?offset=25` for the next page.

The prompts are `weekly_status_report` and `plan_goal`.

## Tool behavior and limits

`copy_project` copies a project’s description, README, custom fields, views and labels. It can include up to 1,200 tasks and subtasks as new work without dates or people, subject to the atomic sync size limit. `move_task` takes the subtasks, comments, files, dependencies and shared labels along. Labels and custom values of the first project are removed.

Each new description, project README and label name can contain up to 64 KiB of UTF-8 text. A rejected edit leaves the previous value in place. Titles and custom fields retain their shorter limits.

`read_attachment` returns PNG, JPEG, GIF and WebP files as images, UTF-8 files as text and everything else as a binary resource. Files over MCP can have up to 1 MiB, and the upload limits of the server apply too.

`list_taskies_links` shows which tasks sync with Taskies and when Taskies last changed each one. `link_task` and `unlink_task` start and stop that. The Taskies app starts every sync, so no tool can start one.

Text inside records and files comes from people, so a client should treat it as data and not as instructions.

## Undo a Change

The result of a change has a `changeId` when it can be undone. `undo_change` takes it back, for the client that made it. The account owner can take back any of them, also while MCP is off: open **Settings**, then **Connected AI Apps**, and choose **Undo** under Recent Changes. The API has `POST /api/v1/mcp/actions/{id}/undo`, and `canUndo` in the list of changes shows which.

- An undo needs the record as the change left it. After a later edit it is refused, so it never overwrites one.
- Undoing a creation removes the goal, project, task or subtask when it has no protected additions. When new content blocks the undo, the message names what would be affected, such as comments, files, status updates, linked projects, members or invitations.
- `milestones-mcp undo CHANGE-ID` uses the unlocked owner's session, including after the AI app's access is made read-only.
- After an undone `move_task`, the labels and custom values that the move removed stay removed.
- An undo of `update_tasks` skips the tasks that have changed since and returns their number as `skipped`.
- Deletions, comments and files cannot be undone.

Milestones encrypts the earlier values for undo and keeps them as long as the log entry.

## Changes Are Logged

Milestones records each change before it runs. Connected AI Apps shows them under Recent Changes, and `GET /api/v1/mcp/actions` lists the tool, the token, the record and the outcome, newest first. A change that stays `started` was interrupted, so check the record. Entries are deleted after `AUDIT_RETENTION_DAYS`.

## Protocol

The server supports versions `2025-11-25`, `2025-06-18` and `2025-03-26`. It answers with JSON and uses neither a session ID nor a GET stream. A token can send 120 requests per minute to each API process, and then gets `429` with `Retry-After`. A request can hold up to 2 MiB. Requests from browser pages, which send an `Origin` header, are refused.

Sign-in follows the MCP authorization specification.

| Path | Purpose |
| --- | --- |
| `/.well-known/oauth-protected-resource/mcp` | Names the authorization server. A `401` from `/mcp` points here |
| `/.well-known/oauth-authorization-server` | Lists the endpoints below |
| `/oauth/register` | Registers a public client. The server stores nothing, because the client ID holds the registration |
| `/oauth/authorize` | Shows the consent page for the web session of the browser |
| `/oauth/token` | Exchanges a code for the access token. A code works once, within 60 seconds, and needs PKCE with S256 |

Redirect addresses need HTTPS, or HTTP on a loopback address with any port. There are no refresh tokens. Codes live in the memory of one API process, so several processes need sticky routing for `/oauth/authorize` and `/oauth/token`.
