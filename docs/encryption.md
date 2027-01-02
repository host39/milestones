# Data Encryption

Milestones encrypts every account’s planning records and files. **Settings → Encryption** lets you choose who can open them. [ADR-006](./adr/006-end-to-end-encryption.md) describes the design.

Each live goal and project has its own encryption key from creation. Sharing a goal or project for the first time grants access to the existing records. Moving a project changes its inherited audience and preserves its direct grants. Moving a task between projects re-encrypts the task and its related records for the destination. An account label can have a copy in each project that uses it. Two devices editing the same project may need to refresh and retry if the project changed at the same time.

## Who Can Open My Data

- **The server can open my data** is the default. Signing in creates or opens the vault automatically. The server holds a copy of the account key, so another device can sign in and open your data without a separate secret. A password reset keeps access to the data while the server still has its copy.
- **Enable end-to-end encryption** gives the key to your devices. Save a recovery key and another way to unlock before enabling it. The device replaces the account and sharing keys and renews the groups you manage. Give other devices one of your unlock methods. People who share your work may need to verify your updated sharing identity.

When only your devices can open the account, losing every way to unlock it can make the data unrecoverable. Save the recovery key somewhere you can access independently of your Milestones devices. The password slot becomes stale after some password resets. Unlock with a different method and replace the stale slot in Settings.

To give the server access again, open the account on a trusted device and choose **The server can open my data**. The device gives RSAuth a copy of the current data key. Your records stay in the same encrypted format.

## Sharing

A shared project or goal has its own encryption key. The server still enforces the membership and role. Your device also checks the group’s signed membership. With end-to-end encryption enabled, your device reuses a code-verified key when the saved contact name still matches. Review first-time contacts and changed keys or names. You can compare the code over another channel. If a member allows their server to open their data, that server may be able to open the share through that member’s key.

When an owner removes a member, the group key change and the membership update commit together. New records use the updated key. A member can keep copies they already opened. See [Data on the Server](./server-data.md) for what the installation can still see.

Your device can repair a missing shared record from a saved sync snapshot when it can verify the exact encrypted version it previously read. A partial repair leaves the saved sync position in place. The device keeps the last reviewed copy available while it writes a newer cache, so an interruption between those saves can be retried.

## Backup and Restore

Open **Settings → Download Backup** to export your whole account from your device. You can leave out attachments or protect the download with a password. The device reports records or files it could not include. Keep a complete backup before replacing your account’s contents.

The [local AI connector](./mcp.md#backups) can also save a checked backup on your computer after you configure it in a terminal. Hosted AI connections do not have a backup tool.

**Settings → Import Backup** shows the archive before applying it. A merge stops if the IDs already belong to your destination account. A transfer to another account on the same server can reassign only IDs owned by other accounts after you confirm the conflict preview. The device preserves references inside the archive, including attachments and external Taskies IDs. Choose **Replace All Planning Data** only with a complete whole-account backup that includes attachments. When replacement commits, access to your shared goals and projects and any pending invitations you sent end, even if a restored record has the same ID. Incoming shares and invitations remain. Goals and projects that are kept use their existing groups with a new record history. Records whose groups are missing start in the account space until the next device sync. Invite people again to share them.

### After an Installation Restore

A server restore may bring back older records, keys or shares. An account the server can open opens automatically. When a private account sees older vault information or sharing history, ask the administrator to confirm the restore before accepting it. The device still needs one of the restored vault’s unlock methods. Review the current members before sharing again, since a restored copy can bring back earlier members.

When the app reports missing work or conflicts, review the server’s current records. The recovery notice can save one merge-only ZIP with verified earlier planning records from goals and projects you own, including a space missing from the restored server. Work shared with you, attachments, comments and status updates are excluded. **Keep Server Version** deletes the reviewed local copies together after you confirm the ZIP. **Signing out clears the copies kept by this browser.** Read the recovery notice before signing out or clearing site data.

The Android app can also show the restore notice. If missing work was saved on your phone, keep Milestones installed and leave its app data in place. To download an earlier ZIP, use a browser that saved its own copy of the work before the restore.

## Devices and Account Recovery

Milestones keeps the Home directory in memory while the workspace is open. It asks the browser to delete the retired plaintext Home cache when the app starts and when the workspace closes. Milestones never creates, reads or migrates that cache.

A browser keeps its key until sign-out or session expiry using RSAuth’s browser storage. The Android app keeps the key behind the device’s secure storage. Sign out on a shared device when you finish. Review and end sessions you no longer recognize in **Settings → Active Sessions**.

On a server that offers password recovery, verify an address under **Settings → Recovery Email**. Use **Forgot password?** at sign-in to get a recovery code or link. After you set the new password, sign in again and complete your usual second factor if required. Android opens the selected server’s recovery page in your browser. If your account uses end-to-end encryption, bring an existing unlock method to open the records after signing in.

If you lose every private unlock method, use **Start Over** only when you are ready to delete the account’s planning records and outgoing shares. A recent sign-in is required. Start over from an approved device, then open a fresh vault. A backup you exported independently can be imported again.

If the server lost its configuration key, the operator can restore it from the separate secret backup. A device that can still open the affected account can repair the server’s copy from Encryption settings.
