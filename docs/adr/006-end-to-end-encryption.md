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

Sharing uses dedicated group keys. Roles in the database limit access and signed membership controls which devices can open the records. Devices retain their reviewed trust and sharing history. Removing access excludes the former member from subsequent group keys. Recovery does not automatically republish earlier shared work.

A device ignores a goal or project record assigned to the wrong shared space and reports the affected space. An existing or newly opened device reads the original record when it is available in its proper space. [#400](https://github.com/host39/milestones/pull/400)

## Backup and Lifecycle

The device assembles and validates planning archives. The server can confirm reserved identities before a transfer and enforce collision and replacement guards in the committing transaction. Fresh installations have one current PostgreSQL baseline. Starting over removes the vault’s dependent planning content, and cleanup retires its files and owned groups. Operators store the RSAuth server key separately from their database backups.

[Data Encryption](../encryption.md) covers the user workflow. [Data on the Server](../server-data.md) lists the storage boundaries.
