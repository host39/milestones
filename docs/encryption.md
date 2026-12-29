# End-to-End Encryption

An account can choose that the server stores nothing it can read. It is off by default and covers the whole account. The operator offers it with [`AUTH_VAULT`](./env.md). [ADR-006](./adr/006-end-to-end-encryption.md) explains the design.

## Turn It On

1. Sign in, open **Settings**, then **Encryption**. Creating a key needs a recent sign-in.
2. Choose your sign-in password or a separate passphrase. With the password, signing in also unlocks your data.
3. Save the recovery key. It is shown once.

**Losing every way to unlock loses the data.** Neither the operator nor Milestones can recover it. The same page adds passphrases and security keys, replaces the key and turns encryption off again. If it is interrupted, open it again to finish.

Resetting a forgotten sign-in password does not unlock the data. Unlock with another way, then add the new password.

**Change Password** in Settings is available for accounts without an encryption vault. On Android, sign in with a Milestones password. Use the web app when RSAuth requires a second factor, or your sign-in provider to manage a provider password. RSAuth checks the current password, keeps the current session signed in, and revokes other sessions and access tokens. With vaults enabled, password changes from Settings require a database pool of at least two connections. Accounts with a vault need an unlock flow that can rewrap the password slot under the new password.

## Replace an Account Key

**Replace Key** changes the key for your private records. Save the new recovery key, unlock your other devices again and add your security keys again.

Your sharing code changes in the same step. Everybody you share with has to compare the new code with you before sharing goes on. Shared goals and projects of yours get a new key when your device next synchronizes, and those of others when their owner accepted your new code. After that, a lost device cannot open new shared work. It can still open what was shared before. Choose **Review and End Sessions** before you create the key. End the lost device’s session or choose **End Other Sessions** to keep only your current session. If the server does not offer session management, contact its administrator. Signing a device out cannot erase copies it already has.

## What the Server Still Sees

Your name and username, how many records of which kind you have, their sizes, when they change, and who you share with. One of these records remembers which notifications you read, so the server sees when you read them, but not when you are told something or what it is about. Questions to the assistant pass through the server to the AI provider, and both can read them with the summary that is sent along.

The server also delivers the app. Whoever controls it could deliver a changed one, so encryption protects against a stolen database, disk or backup and a curious operator, not against an operator who attacks you.

The server reserves each planning record’s ID, kind and owner across encryption changes and deletions. A task and a subtask both count as work. A backup can restore the same IDs to the original account. An ordinary import of those IDs into another account fails without saving changes. For a destination account without end-to-end encryption, [confirm a transfer](./deployment-container.md#account-exports) to assign new IDs where needed.

If two encrypted accounts already used the same ID before reservations were added, both copies can still sync. Neither can turn encryption off while the ID is ambiguous. If one copy was already in an unencrypted account, that account keeps its reservation.

Conversion failure logs retain stable error codes. PostgreSQL validation failures log SQLSTATE. These entries omit record contents and database error messages.

## What Doesn’t Work

| Feature | Why |
| --- | --- |
| Backups that the server writes | It cannot read the data. [Your device writes them](#back-up-and-restore). A copy of the database still holds the sealed records. |
| Hosted AI apps (MCP) | They read through the server. AI apps on your computer work with [`milestones-mcp`](./mcp.md#ai-clients-on-your-computer). |
| The link with Taskies on the server | Both apps would need the same key. |
| Sharing with people who don’t use encryption | They have no key. |

## Share Encrypted Projects and Goals

Both people need encryption. Before inviting someone or joining their project or goal, check the account and compare the key code over a call or in person, including when you have shared work before. Each shared project has a key of its own.

The first name you confirm for a key stays in your encrypted account. **People**, invitations and inbox notifications show the saved name alongside the current name and username when the device can match the key. An open invitation hides the recipient’s username until they join.

Removing someone from a goal ends their access through that goal. A separate project invitation can still give them access. For older projects you may need to confirm who has direct access. When someone loses their last way into a project, your device changes its key. They can still have copies of what they read earlier.

If a sharing change is unfinished, refresh and check **People** for a pending key update. If the person you removed is still listed, remove them again. A task that is too large or an attachment whose file is missing can also hold a change up. Shorten or delete it in the project that you stopped sharing. Unrelated work stays available. Once the key update completes, the former member cannot open records written with the new key. They can still read earlier copies they kept. To give them access again later, send a new invitation.

Someone who left a project or goal gets its key again only after they accept a new invitation and open Milestones. Until then the app tells the owner that they gave up the key.

- The encrypted copy contains the project’s labels and any account labels assigned to live tasks or subtasks. The viewer’s label picker shows labels in use.
- A task’s links to other apps stay private. Deleting a task removes its text and comments from the shared copy. People who already had access may have saved them.
- You are told about assignments, mentions and comments like in other projects, once the app is open and unlocked. Turning encryption on starts with all of them on.
- Only the owner can change the details of a shared goal or project. Editors can add, edit and delete tasks in its projects. The server refuses an editor who changes the project itself: its title, goal, settings, archive state or deletion. An editor with a changed app can still write anything into tasks, comments and the project’s progress, and the server cannot verify the author named in a comment.

Encrypted comments retain the author’s account ID after the person leaves. The server resolves a name only while the two accounts share a space. A comment can still be read when its author’s name is unavailable.

If a task moves while you’re writing a comment and the thread becomes unavailable, use **Select Comment Text** and copy your draft before closing the task. The draft stays in the open task on this device. The app won’t post it to the task’s new location.

## Back Up and Restore

When a device reports older data or an unverified removal, check the affected projects before editing. Every deletion leaves a sealed proof, so a record that is missing without one may have been withheld by the server. Compare your recent work with another device or a backup.

**Download Backup** and **Import Backup** in **Settings** work on your device. The server gets nothing of the file, and only sealed records of what you import. The archive is the same as that of [any other account](./deployment-container.md#account-exports), so it also restores into an account without encryption, and the other way round.

If a server restore brings back only part of a deleted project, tasks can be left without their project. They stay encrypted in the account and Milestones warns you. Full backups and turning encryption off wait until another device has them again. You can still back up individual intact projects.

- The app suggests an archive protected by a password. Without one, anybody who gets the file can read all of it. Nobody can recover the password.
- The backup preview lists missing data by kind, count and an example ID. You can merge the readable data from an incomplete backup. If another device converts a text field to single select while you add a text value, the backup keeps the task and its history and lists the missing value under work items. Open the task’s **Custom Fields** to copy the earlier text. **Clear Earlier Text** removes that value when you’re ready to make a complete backup or turn encryption off. If a saved choice is no longer available, **Clear Earlier Choice** in the task’s **Custom Fields** removes that value. Until then, a backup reports the missing choice with the affected task. A file uploaded after another device deletes its goal stays encrypted in the account, and a backup that includes attachments lists it as missing. In the browser or PWA, open **Settings**, **Encryption**, then **Files From Deleted Goals**. Use **Download a Copy** to save an unencrypted copy. The original file stays encrypted in the account until you confirm **Remove Retained Copy**. Confirm that you have saved any copies you need before removing the retained files to turn encryption off. Keep the original account and any other device copies until you have recovered the rest.
- **Replace All Planning Data** needs a full backup with attachments. Stop sharing your own goals and projects before replacing the data.
- Your device holds the whole archive in memory, so it can have at most 512 MiB. Select fewer projects or leave out the attachments of a larger account.
- A backup does not have your keys. Keep the recovery key as well.

## Devices

If a project or goal shared with you is temporarily unavailable, Milestones keeps the rest of your workspace open and shows a notice for that share. Refresh to try again.

When devices edit the same links at once, an owner's device checks them after synchronization. It keeps one copy of each label assignment and dependency, choosing the lowest ID. A deleted label cannot be applied again. When a task moves, account-wide labels follow the task and its subtasks. Project labels stay in their project. The device checks dependencies in a consistent order and removes links that lead back to a predecessor on the same path.

**Stay Unlocked in This Browser** saves the key across reloads. Scripts running on the Milestones site can use the browser’s saved key to unlock your data. Leave this off on a shared computer.

- **Sign Out** clears this account’s saved key and encrypted records from this browser before contacting the server. If sign-out fails, retry when connected to end the server session.
- When the server confirms the session ended, the browser clears the saved key. It keeps encrypted records to speed up your next sign-in. Choose **Clear Encrypted Cache** on the sign-in page to remove these copies for all accounts in this browser. Losing the connection alone leaves the saved key and records in place.
- Each browser clears its readable Home cache when it learns that encryption is on. Encrypted workspaces use the tab title **Milestones**. Turning on encryption cannot erase titles already saved in your browser’s history.

The Android app opens encrypted accounts too. Signing in with your password unlocks them, or enter your passphrase or recovery key. **Stay Unlocked on This Phone** keeps the key behind the Android Keystore. Turn it off in the app’s settings to be asked at each start. Security keys, turning encryption on or off, replacing keys, backups and sharing need the browser.

Turning encryption off ends it for the device you do it on. Each other device stops and asks once.

A browser or phone remembers that it saw your account encrypted, also after you sign out. It asks you before it continues when:

| Message | What happened |
| --- | --- |
| **Encryption Is Off** | The server says that the account is not encrypted. Continue only if you turned encryption off yourself. |
| **The Server Is Behind** | The server sent older keys than this device has seen. Continue only if its administrator restored a backup. |
| **Let Them In** | The server names someone in a shared project whom none of your devices let in. Compare the code of their key first. |

After a server restore, check tasks, files and sharing on each device before clearing its saved records. A device can resend changes from a private account when no one has edited the restored copy yet. If two histories have diverged, the device shows the server’s current records and preserves its older encrypted copy. Matching version numbers do not prove the contents match. Keep that device’s storage until you have checked what is missing. Recovery notices can show the names of missing attachments from your earlier private work and projects you own and still share. If an earlier copy contains many missing attachments, more names can appear after the next sync. Attach the originals again when the backup predates the files.

If the server and your browser both changed after a restore, the current server version opens. Choose **Recover Earlier Copy** before signing out or clearing the encrypted cache. **Download Earlier ZIP** saves this browser’s older private planning records. Anyone with the ZIP can read it. Compare its `data.json` with your current work and copy across the changes you want to keep. This ZIP excludes shared spaces, attachments, comments and status updates. It cannot replace all planning data.

**Keep Both for Now** leaves the earlier copy in the browser. After checking the file and recovering what you need, confirm **Keep Server Version** to delete only the reviewed private copy. If another tab changed it, download it again. Recovery supports up to 100,000 cached records and 64 MiB each for local records and the ZIP. If a record no longer opens or the export fails, leave the encrypted cache in place and check another device.

The Android app can also show the restore notice. If missing work was saved on your phone, keep Milestones installed and leave its app data in place. To download an earlier ZIP, use a browser that saved its own copy of the work before the restore.
