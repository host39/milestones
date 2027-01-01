# ADR-007: AI Apps and Taskies for Encrypted Accounts

## Status

Accepted. #401 replaces the earlier division between readable and encrypted accounts.

## Decision

The hosted MCP connector opens an account for a bounded job through RSAuth when the account allows its server to open the data. The job runs the existing planning engine. It enforces token scopes and the account’s project limits, honors project exclusions, and logs writes for review and undo. The job drops the key with the account snapshot. Users can pause access and disconnect a client independently of their ordinary sessions. A hosted project creation, copy, or move saves the group placement with its sealed records. A move keeps direct grants and inherits the destination goal’s audience.

The local `milestones-mcp` process opens the same records on the user’s computer. It can obtain a permitted server-held key or unlock with a device-only key. Its token and key stay with the local process and its secret store. A Copilot plugin follows the same device-side model. The AI service receives the tool arguments and results used in the conversation.

After terminal consent, the local MCP connector can create and verify whole-account backups in the account holder’s chosen private folder. These tools require a whole-account grant and honor project exclusions by refusing the backup. The connector returns filename and summary metadata. Its password and archive stay on the device. Backup import stays in device Settings, and hosted jobs offer no backup tools.

Taskies initiates each sync. Its native client sends the signed-in owner’s bearer session and `X-Taskies-Link: 1`. The [server settings](../env.md) enable previews, reference writes, task creation and deletion separately. When the owner allows server access, RSAuth opens the account for one bounded job. The device engine checks the peer’s sequence against the encrypted snapshot and applies linked changes through the ordinary task and label writers. A concurrent change can require a fresh pull.

Task links, imported time entries and recurrence summaries stay in the owner’s private space, including when a task belongs to a shared project. Removing a reference also removes its imported details. With **Only my devices can open it**, the hosted endpoint refuses reads and writes. People can still view and edit their saved references on an open device. Cross-application sync also requires [Taskies #347](https://github.com/host39/taskies/issues/347).

## Consequences

Server work is bounded by the queue, encrypted read budget and deadline. A locally opened account can work within the local device’s capacity. The application cannot run a hosted planning tool when the account withholds its server key. No hosted request is forwarded to a browser with an open vault.
