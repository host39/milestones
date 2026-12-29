# ADR-006: End-to-End Encryption

## Status

Accepted

## Context

An account can choose that the server stores nothing it can read ([#241](https://github.com/host39/milestones/issues/241)). RSAuth has the cryptography: a vault of keys per account, ways to unlock it, an envelope for records, an encrypted file format, and the checks a server makes. Milestones writes no cryptography of its own.

Milestones answers from PostgreSQL today: filters, views, boards, ordering, search, progress and dependency checks are SQL. For an encrypted account that work must move to the device, and both kinds of account must keep answering alike.

## Decision

### One Set of Rules

The planning routes and services run in two places from the same source:

| Part | Server | Unlocked device |
| --- | --- | --- |
| Routes (`packages/planning`) | behind the RSAuth guard | called in process by the web app |
| Services and rules (`packages/core`) | same | same |
| Repositories | `packages/database`, PostgreSQL | `packages/device`, in memory |
| Keys, synchronization, sharing | which key is current, who has which role | `packages/client` |
| Built as | `apps/api` | WebAssembly (`packages/wasm`) |

The web app sends every planning request through one function. For an unlocked encrypted account that function calls the WebAssembly module instead of the network, so screens do not know the difference. The API tests also run with every account encrypted, on two devices that take turns, which keeps both from drifting.

Rejected: writing the views, filters and search again in TypeScript (two sets of rules), and encrypting single columns while the server keeps sorting and filtering (it leaks order, equality and structure).

### What the Server Stores

A record is in a **space**, which is everything that one key opens. The server keeps the space, the kind, the ID, the version, the ID of the key, the position of the change, and the sealed content. Everything else, including which project a task is in, is inside the sealed content. The space, kind, ID and version are also bound to the content, so a record that was moved, swapped or rolled back does not open.

| Space | ID | Key |
| --- | --- | --- |
| Everything the account does not share | the account | the account's RSAuth vault |
| A shared goal, or a shared project | an RSAuth group | the group's key, wrapped for each member |

- A device reads each space after the last position it has. It sends one edit across all affected spaces in one request. Above 1000 records or 8 MiB of JSON it uses the backup restore route, with the same checks and a limit of 128 MiB. Each record names the next version. If any version is stale, PostgreSQL rolls back the edit and the server returns `SEALED_CONFLICT`. The device reads again and repeats the edit. Only independent repairs and key rotation can run in batches.
- The change stream tells other devices to read. It carries no content.
- A new or updated comment, attachment or label assignment in a shared space includes the last space position the device saw. Moving work out of that space has the same precondition. The server checks the position again under the write lock. After a conflict the device repeats the edit against the original task path. If access ended or the task moved, the edit fails. No parent ID is exposed to the server.
- Every sealed record must have the current key of its space (`ENCRYPTION_KEY_REPLACED`).
- A removal carries an RSAuth envelope containing JSON null. It uses the same space, kind and ID as the live record and its next version. The device checks the envelope and its value before removing the local row. A move writes the destination before sealing the removal in the source space. A space can end once only removals remain.
- The database counts removal envelopes toward the owner's quota. A removal drops the file reference. When replacing a private key, the device seals the removal again even if that ID now has live content in a different space.
- The routes that work with plaintext answer `409 ACCOUNT_ENCRYPTED`, except the change stream and a chat without project data. A database trigger refuses a plaintext record that passed this check just before encryption was turned on.
- Each file has a random key of its own, which is in the sealed record of its attachment with the name and type. Sharing a project or replacing a key leaves files as they are. The record names its file outside the sealed content, so the server can check access, count the storage, and remove files that no record names.

### Sharing

A shared goal or project gets a space and an RSAuth group ([ADR-024 of RSAuth](https://github.com/atb00ker/rsauth/blob/main/docs/adr/024-sharing-between-encrypted-accounts.md)). Each project of a shared goal has a space of its own, which names the goal.

- Access needs a membership in Milestones, which has the role and the open invitation, and a seat in the group, which has the key. Deleting the membership revokes the app's read and write access. The owner's device seals a removal in the private `inbox` before requesting the membership deletion. Owner devices check these decisions before assigning seats. A seat is an invitation until the member's device accepts it. It does so for every space that the person joined in Milestones. An old invitation or group seat cannot override a removal they have read.
- Goal access and direct project access are separate. When removing a goal member, the owner preserves independently confirmed project invitations. An older project seat alone does not establish a direct invitation. If the server still lists one, the owner must review it. An explicit new invitation replaces a removal.
- RSAuth changes the group key when the owner removes a seat. The private write, membership deletion and group change are separate requests. After an interruption the next sync retries the group change. Unrelated work still opens while a record or group change is blocked. The owner sees an unfinished change if the membership remains and can retry the removal. Completed renewal excludes the former member from the new group key. Earlier copies and keys they kept remain usable for the records already encrypted with those keys.
- Somebody who left a group gets a new seat only after their own device asked for it, once they accepted an invitation again. Until then the owner sees who is missing, and everybody else still gets their seat.
- The owner has the group's only managing seat. The device saves what it knows about a group only after the server took the change ([#287](https://github.com/host39/milestones/issues/287)). The app asks the owner to check the invitee's key code and uses the identity and trust available on that device. A fresh device may have to verify the person's identity again.
- Account-wide labels assigned to live work in a shared project are copied into its space. Project labels stay in their project. Links to other apps and deleted task text stay outside the shared projection. A dependency can appear in the shared spaces it touches. Access to an endpoint still depends on access to its project.
- The server enforces roles by kind of record. A viewer reads. An editor changes tasks, comments, files, status updates and label assignments. Only the owner can write goal, project, field, view and label records.
- A project is two records with one ID. The owner's `project` has the title, goal, deletion, archive state and assistant exclusion. The `progress` has what every change of a task moves on: the revision, the status and the time of the last change. An editor may update the progress and cannot remove it. A device ignores a progress that is unreadable, older than the project or impossibly far ahead, and the owner's device replaces an unreadable one. A member's device still cannot tell which editor sealed a record.
- A device takes from a shared space only what belongs there: the shared goal or project itself, and records of the owner that hang on it. The account's own space comes first, then the spaces it shares, then those of others. Everything else is reported with the space it was found in and never replaces a record from another space. The server also reserves the ID of each goal, project and task for the owner who used it first.
- Current names and usernames come from the server within the account’s sharing context. The device keeps confirmed names in its private encrypted inbox and displays them when it can match the active sharing key. A comment stays with its project when its author leaves, and the app can show a generic author when it has no display name.
- Encrypted accounts share only with encrypted accounts.

### Where Each Feature Runs

| Feature | Encrypted account |
| --- | --- |
| Goals, projects, tasks, fields, views, dependencies, comments, status updates, activity | on the device |
| Search, filters, progress, schedule warnings | on the device |
| Daily progress samples, new iterations | on the device, when it opens |
| Attachments | sealed on the device; the server stores bytes and enforces the size limits |
| Assistant | the device builds the context and sends it with the question; the answer is stored sealed |
| Sharing | with a key for each shared goal or project |
| Notifications | on the device, from the records that it reads |
| MCP | off on the server; a program on the person's computer has the same tools ([ADR-007](./007-ai-apps-and-taskies-for-encrypted-accounts.md)) |
| Taskies link on the server | off; both apps would need the same key |
| Backups | written and restored on the device, in the browser |
| Backups by the server | off; it cannot read the records |
| Android app | on the device, for what the app shows. Security keys, changes to the encryption, backups and sharing need the browser |

Questions sent to the assistant are read by the AI provider the owner configured. The settings page says so. [End-to-End Encryption](../encryption.md) is the guide for people who use it.

### Notifications

The device that assigns, mentions or comments writes into the sealed record whom that concerns. Later the records no longer tell, because a text has changed or someone has left. Every device of the people it concerns finds the notifications of the last 90 days there, so all of them show the same ones.

Being told something uploads nothing. Otherwise the server would see who was mentioned by who answers a change with one of their own. The account's private `inbox` also contains read receipts and notification preferences. Turning encryption off discards the private sharing decisions after sharing has ended.

A member with a changed app can name people whom a change does not concern, just as they can write in the name of another member.

Rejected: a notification as a record of its own, which shows the server when somebody is told something, and two devices would both create it.

### Backups

`packages/backup` writes and checks the archives, on the server and on the device. An archive of one restores on the other, and the API tests compare the two. A password makes it an age file, with the same cost as on the server. The app suggests that and warns about a readable file.

A restored backup is sealed on the device and sent in one request (`POST /api/v1/sealed/restore`), which the server saves as a whole or not at all. Its files are uploaded first. If the request fails, they are removed after a day like any other file that nothing uses.

A backup can take the place of everything only if the account is still as the preview showed it, and only while nothing of it is shared. A record that replaces another one goes on from its revision, so that no device takes one for the other.

Rejected: sending a restored backup in the batches of other changes. After an interruption a part of it would be there, and a second attempt would stop at the records that overlap.

### Turning On, Turning Off, Replacing the Key

Turning encryption on or off replaces the planning records in one transaction. Vault setup or removal and file cleanup happen separately. An interrupted replacement leaves the current planning records in place. Unreferenced staged files expire after a day. After encryption is enabled, retired plaintext files may remain on disk until background cleanup removes them. [Data on the Server](../server-data.md#leftovers-and-copies) describes which entries stop working at commit and which copies remain.

1. **On**: create the vault with a recovery key. Read every record in plaintext with its fingerprint, seal it, and send all of it. The server reads the account again under a lock, compares the fingerprint and the list of records, and replaces the plaintext, its search index, activity and assistant history.
2. **Off**: read and open every record, and send the plaintext with the position it was read at. The server checks each record with the rules of `packages/core` and replaces the sealed ones. The device disables the vault last.
3. **Replace**: rotate the vault together with a new sharing key, then seal the records of the account's own space again. Every group gets a new key. Ending other sessions is a separate action.

The request that rotates the vault carries the new sharing state, so there is no moment with a new account key and an old sharing key. The sharing state opens with the current key only. Somebody with the retired key cannot offer a new device a sharing key of their own.

Afterwards the owner's device changes the key of every group it manages, signed with the new sharing key. In groups of others the device waits until their owner accepted the new code. Members see that the owner's key changed and compare codes before sharing goes on. Records that nobody rewrites stay under the earlier group key.

The end of encryption is signed with the account key. The device where the person turns encryption off signs it. The device asks the server first whether something shared still needs the keys. Every other device asks the person, also when it gets a signed end, because a server can keep one and show it later.

A vault without an encrypted account means that turning on or off was interrupted. The settings page offers to finish either way. Both directions need sharing to have ended, because the two kinds of account cannot be in one goal or project.

Encryption is off by default. Without a recovery key the app does not turn it on. Losing every way to unlock loses the data, and the page says that before it starts.

Rejected: uploading the other copy in steps with a frozen account. Every step needs its own way to continue or go back, and the account cannot be edited in between. One request is limited to 128 MB, about 100,000 records.

### The Key on the Device

The module and the keys live in a web worker that has no network access. The page passes its requests on, and those are sealed already.

The browser keeps the key in memory, so a reload asks to unlock again. **Stay Unlocked in This Browser** stores it in IndexedDB under a non-exportable wrapping key. A script running on this origin can use that wrapping key to recover the saved key. Signing out removes the saved key and sealed records locally before asking the server to end the session. A confirmed session denial clears saved keys and offers to clear the encrypted cache at sign-in. Offline or failed verification alone leaves that cache intact.

The browser caches sealed records by account and space. Before reusing a cache, the worker checks the sharing identity, the number of records and the last position. It reads from the beginning when those checks fail. Each cache update checks which tab last opened the space in the same IndexedDB transaction. A tab with an earlier cache lease cannot append to or delete a newer copy. Confirming that encryption is off clears the saved keys and sealed records.

The Android app runs `packages/client` in its Rust part. The engine has no network access and is not a command that the web view can call. It exchanges messages only with the app’s Java code, which holds the session and may send the engine’s requests only to the addresses for sealed records and the vault. Every planning request of an encrypted account goes to the engine. While it is locked, or if the server answers that the account is encrypted, the app shows the unlock screen and sends no planning request.

The phone keeps the key in a file sealed by the Android Keystore, unless the person turns that off. Sealed records are kept in the app’s private storage. Signing out removes both, but not the memory that the account is encrypted.

Rejected: the WebAssembly module in the web view. The key would be in the part of the app that shows content, and the Java code would have to trust it about what is sealed.

### A Server That Lies

The server decides what a device gets to read, so a device checks each answer that could make it send something readable, or seal something for the wrong people.

| The server says | The device |
| --- | --- |
| The account is not encrypted | asks the person first. The browser and the phone remember encrypted accounts after signing out, by ID and by the name typed at sign-in, so another account under that name is noticed too. Nothing is sent in plaintext while the account is locked |
| An older vault, an older or missing list of accepted keys, or another sharing key under a replaced key | checks against what this device remembers. A new device lacks that history |
| Somebody is in a shared goal or project | gives them the key only if a device of the owner let them in. The group is signed by the owner's devices and says who that is |
| A name belongs to an account whose key the device already knows | shows the account name and key code again before inviting or joining. The device shows any earlier name saved for that key and waits for confirmation |
| A pending invitation has an encrypted title | checks the group and keeps existing trust history. A first preview leaves saved trust unchanged. The device records the group after joining |
| A shared space of this account is for another goal or project | compares it with the private `inbox`. The owner's device writes there which goal or project a group is for before it makes the group. A space that is missing there, or names something else, is closed and gets nothing |
| A space that ended is back | gives it nothing. The owner's device notes the end in the private `inbox` before it asks the server to delete the space |
| A space of somebody else is for another goal or project | checks the owner and target against the open group and uses the record owner when routing changes |
| A shared space contains a goal or project record for a different target | ignores the record and reports the affected space. An existing or newly opened device reads the original record when it is available in its proper space ([#400](https://github.com/host39/milestones/pull/400)) |
| The account's own space belongs to somebody else | stops |
| A record under a replaced key, after everything was sealed again | refuses it |
| Fewer or older records than before | compares the space’s history ID and position with the saved copy. When an installation is restored, each space records the previous history ID and the position in the backup, then gets a fresh ID. A device on that previous history may resend missing private work before other edits arrive. When the histories diverge it reads the restored space from the beginning and preserves the older encrypted copy for recovery. The notice asks the person to check the result |
| A removal without a valid envelope | warns the user. An active device can resend a known private record. It does not automatically republish shared content |

A security review found these cases ([OWASP severity](https://owasp.org/www-community/OWASP_Risk_Rating_Methodology) assumes that somebody controls the server):

| Finding | Severity | Fixed by |
| --- | --- | --- |
| After unlocking, a server that changed its answer to "not encrypted" got everything in plaintext | High | the first row above |
| A server could seat a person whose key the owner accepted earlier in another project | High | the device verifies the group state and requires the owner’s decision for a new direct invitation. |
| A server could direct an invitation for a typed name to a previously accepted key | High | the confirmation step shows the saved name and key code before sending the invitation ([#291](https://github.com/host39/milestones/issues/291)) |
| A server could point a shared space at a private project, which was then sealed for the people of that space | High | the owner's private list of groups, with what each one is for and whether it ended ([#290](https://github.com/host39/milestones/issues/290)) |
| A server that kept an ended space could bring it back, and its former members read new work | High | the same list |
| A replaced key could still make records that every device accepted | Medium | the device refuses records under a replaced account key |
| An older list of accepted keys was taken after a restart, and a missing one started over | Medium | the second row |
| After a key was replaced, whoever had the old one could bring a sharing key and accepted people of their own, together with the server | Medium | the sharing key is replaced together with the account key, and a sharing state under the replaced key is refused on every device ([#301](https://github.com/host39/milestones/issues/301)) |
| A server could swap two projects that others shared, and the device hid their records without a word | Low | the device checks each known space’s owner and target before routing records |
| A restored server lost changes that devices still had | Low | history IDs distinguish restores and protect the earlier cache. A device can resend private work before new edits arrive. When the histories diverge, compare the preserved copy against current data and recover the work you need ([#294](https://github.com/host39/milestones/issues/294)) |

What stays possible:

- A new device cannot tell what history was withheld. A removal always carries a sealed marker. The device reports a removal it cannot verify and keeps its earlier encrypted copy.
- A browser that never saw the account trusts the server about it. With a sign-in through an identity provider or a reverse proxy, the server alone says which account that is. The same holds for a phone that never saw it.
- After a restart, a device takes records under a former key of a shared space again, until it has read the space once.
- The installation restore procedure assigns new history IDs. A device that detects diverged histories pulls the restored copy from the beginning, including records whose versions match the cached copy. Restoring PostgreSQL without resetting the histories can leave devices unaware of the restore.
- A new device cannot tell that the server withheld a later private sharing decision. It refuses to use an empty removal in place of the private `inbox`.

### Measurements

An account with 10,000 tasks in Chromium: turning on took 11 s, the first open on a new device 2.8 s, and opening with kept records 2 s. A search took 24 ms and the slowest view 96 ms. The module is 5.4 MB, sent compressed as 1.5 MB, and only encrypted accounts and the encryption settings load it.

## Consequences

### Positive

- Encrypted and readable projects use the same planning screens and editor permissions for task ordering. The encryption guide lists the features that need a readable account.
- A copy of the database shows only how many records of which kind changed when, and who shares a space.

### Negative

- The first open on a device downloads and opens every record, and all of them stay in memory.
- A new query must be written twice: in SQL and over the in-memory records. The shared API tests catch a difference.
- The server still learns kinds, sizes, counts and times of change, and serves the code that the browser runs. Someone who controls the server can serve other code.
