# ADR-006: Encrypted Planning Accounts

## Status

Accepted. The always-encrypted vault model in #401 replaces the earlier optional encryption switch.

## Context

The optional encryption model had two record stores and two implementations of planning. Keeping fields, search, sharing, rules and backup behavior equivalent between them made both paths harder to verify.

## Decision

RSAuth supplies an account vault and sharing identity at the first sign-in. Every account writes the same encrypted records and files. The access setting decides who can open the key. It defaults to a server slot that opens without a separate unlock. Opting into device-only access rotates the account and sharing keys and renews managed groups. Opening the account to the server deposits the current key again through RSAuth.

`packages/device` runs planning, filtering, sorting, search and rules. `packages/client` synchronizes that engine over the sealed record protocol. On an authorized server job, the same engine runs with a key supplied for that job by `VaultService::open_for`. The server stores identifiers, access and ordering metadata, and the ciphertext. It checks access and current key identifiers at write time. It encrypts server-readable secrets using the RSAuth sealer.

## Device and Sharing History

Each device records RSAuth vault memory for the server and the sign-in name. `standing` governs creation, server handover, locked and ready accounts, and refuses an unproven replacement. A private vault that appears older requires explicitly reviewing an installation restore and unlocking the confirmed private header. The browser keeps the current key through RSAuth while the sign-in lasts.

RSAuth’s key ring plans and verifies group changes. Every live goal and project has an RSAuth group and encrypted space with the same ID as the goal or project, including before it is shared. The account space holds private workspace records and retained deleted text. PostgreSQL commits provider groups, Milestones memberships, and sealed records together. Roles in the database limit access, and signed membership controls which devices can open the records. Devices retain their reviewed trust and sharing history. When a guest receives records under a key newer than its verified group snapshot, it checks group membership and placement once more before opening them. A space stays closed if that check still cannot verify access. Removing access excludes the former member from subsequent group keys. Scheduled maintenance uses RSAuth to renew server-held group keys after a member leaves. Device-only accounts renew from an unlocked device. Recovery preserves an earlier owned space when the device can authenticate its saved record inventory and prior group context. It includes those records in an owner-only merge archive. When the device cannot verify the restored audience, the owner can download the earlier copy for manual recovery.

### Sharing Scope

A goal share covers its projects, tasks and subtasks. A project share covers its tasks and subtasks. A task share covers that task and its subtasks. Direct grants add to inherited grants. When a project moves, its inherited audience follows the destination and its direct grants stay with the project. Creating or copying into a shared parent inherits that parent's audience without another prompt.

Authorized hosted project creation, copy and moves use the same transaction for group placement and sealed records. Hosted jobs read only the groups and records the account owns. Direct task shares need a supported task-level representation in RSAuth. [Milestones #454](https://github.com/host39/milestones/issues/454)

### A Server That Lies

These expectations apply to changes that devices can verify. The server can withhold data or refuse service. A device can compare a restored or incomplete history only with evidence it has retained. A server with the account's server-held key can read that account's data as allowed by its access setting.

| Unexpected condition | Expected device behavior |
| --- | --- |
| A device-only account reviews an invitation and the sharing identity differs from the one requested | Ask for confirmation of the reviewed name and key, even if the device has seen that key before. Server-held accounts use the provider identity without a code prompt. |
| A shared space changes owner or target, or reappears after ending | Refuse the unexpected binding. Ignore a goal or project record assigned to the wrong space and report the affected space. Read the original record when it is available in its proper space. |
| A private record disappears without an authenticated removal marker | Keep the local copy. A valid marker carries authenticated record and space identity. |
| A sharing change is interrupted, or the server continues to list a removed member | Keep the last confirmed state after a refused change. Retry an unfinished removal, and exclude the removed member from the renewed group key. |
| A device has a replaced account or sharing key | Refuse a stale write. The replaced key cannot open records written with the renewed key. |
| A restored server presents a different history | Check the history identity as well as the position. Preserve the earlier local copy during reconciliation and keep recovered work private until sharing is explicitly reestablished. |

Editors can change work in a shared project. The owner controls project identity and sharing. A newly admitted viewer receives live project content and its used labels. Retired content and private links stay outside that projection. See the [security review skill](../../.claude/skills/milestones-security-review/SKILL.md) for the corresponding checks.

## Backup and Lifecycle

The device assembles and validates planning archives. The server can confirm reserved identities before a transfer and enforce collision and replacement guards in the committing transaction. An archive merge can include a sharing change. The transfer guard, records, groups, invitations, and success audit commit together. A whole-account replacement commits its reviewed outgoing group changes with the new private snapshot and success audit. Incoming shares stay with their original owners. Fresh installations have one current PostgreSQL baseline. Starting over removes the vault’s dependent planning content, and cleanup retires its files and owned groups. Operators store the RSAuth server key separately from their database backups.

[Data Encryption](../encryption.md) covers the user workflow. [Data on the Server](../server-data.md) lists the storage boundaries.
