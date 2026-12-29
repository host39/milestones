---
name: milestones-security-review
description: Review Milestones changes to access, sharing, encryption, sync, backups, deployment, and MCP scope against the implementation and its tests.
---

# Milestones Security Review

Use this review when changing data access, account or device state, persistence, resource admission, backup and restore, configuration, or an automation connection. Read the local [threat model](../../../docs/security/threat-model.md), [encryption architecture](../../../docs/adr/006-end-to-end-encryption.md), and the [development security guidance](../security-check/SKILL.md) before making claims about a security boundary.

## Review the data path

- Find the check that protects the committed change. Include grants that can change after the initial check. Identify which connection, lock, storage quota, and other limited resources a caller holds while a request body arrives.
- Trace deletion, replacement, restore, copy, and sharing removal through related tables, stored files, and cached copies. Check who can still access each copy and when cleanup runs.
- Check whether a broken record, invitation, or shared space can prevent unrelated work from opening. Verify that recovery preserves usable local work.
- List who may write each field of a sealed record. Review how another device decides which owner, target, version, or membership to accept. Review the saved decisions available on a new device separately from those cached on an existing device. Use the existing RSAuth APIs.
- Verify that an exported archive can pass import validation and restore. Test the preview and the committed state, including attachments and incomplete recovery. Trace memory and temporary storage at the archive limits. Check that neither preview nor import buffers a second full copy of `data.json`.
- Compare results from a limited MCP connection before and after a change outside its approved projects. Check filtered rows, counts, search results, labels, archives, and undo.
- Run [the Compose settings check](../../../scripts/check-compose-settings.sh) when changing documented environment variables. Verify what arrives for both omitted and explicitly configured values.
- Check that each sign-in is bound to the address the person typed, in every client and for every linked app. Check that the device token stays on its device and out of logs.
- Check that a device believes the end of encryption without a question only while the person turns it off there, and that replacing the key also replaces the sharing key.

## Verify the boundaries

Use signed-in fixtures with distinct owners, editors, and viewers. Run only against disposable PostgreSQL databases and separately scoped browser storage. Include a second device for paired edits and a backup, a restored database for recovery, and a damaged sharing fixture for isolation where relevant. Check successful operations and inspect any records, grants, or files whose lifetime is part of the change.

### Existing checks

- Use `apps/api/tests/auth/backups/replace.rs` to check replacement rollback, file handling, and which memberships remain. Include the backup route used by the browser or device under review.
- Use `apps/api/tests/auth/backups/device.rs` for a file upload that crosses goal deletion. Compare the owner’s recovered copy with the original bytes, check that conversion stops while the file is retained, and verify that a stale confirmation cannot remove the file. After confirmed removal, verify that a full backup and conversion succeed and that the other file is unchanged.
- Use `packages/backup/src/tests.rs` to check that checksum errors take precedence over collection errors and that reordered collections restore correctly. Use `apps/api/tests/auth/backups/merge.rs` to compare every restored file with its original at the 256-attachment limit.
- Use `thousands_of_broken_records_do_not_keep_the_app_from_opening` in `apps/api/tests/auth/encrypted/broken.rs` to check that an owner can still open unrelated work when a shared space contains damaged records.
- Use `edits_survive_conflicts_and_a_broken_connection` in `apps/api/tests/auth/encrypted.rs` to check two-device conflict handling, reconnect, and backup preview when the account contains unreadable records.
- Use `a_restored_server_gets_back_what_it_lost` in `apps/api/tests/auth/encrypted/lies.rs` to check recovery after restoring an older database and preservation of the earlier copy when histories diverge. In the same suite, check that only the owner with a retained copy sees missing attachment names from a restored share and that recovery leaves shared work unpublished.
- In the same suite, interrupt removal between the group seat and app membership changes. Verify that the guest can still sync unrelated projects and the owner can retry the removal.
- Use `apps/api/tests/auth/encrypted/privacy.rs` to check the records actually delivered to a new viewer. The fixture opens the live records, checks that private links and retired content are absent, and opens an ordinary deletion marker to check its content.
- Use `apps/api/tests/auth/sealed/history.rs` for a device that tries to change membership after a restore. Check the invitation and private history after a refused change.
- Use `apps/web/tests/encrypted-cache.spec.ts` for two-tab IndexedDB behavior and `apps/web/tests/sharing.spec.ts` for unavailable shared data and unreadable comments. Compare the active editor state with the private workspace in the same run.
- Use `apps/api/tests/auth/mcp.rs` for connection permissions and `apps/api/tests/auth/sharing.rs` for the shared planning API. Read the assertions and exercise the scope and role combinations affected by the change.

Match guide and ADR statements to the implementation and the test evidence. Record any cases that still require a configured identity provider, an additional device, or an upstream API.
