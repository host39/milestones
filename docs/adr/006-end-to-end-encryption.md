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
| Built as | `apps/api` | WebAssembly (`packages/wasm`) |

The web app sends every planning request through one function. For an unlocked encrypted account that function calls the WebAssembly module instead of the network, so screens do not know the difference. The API tests run against both repositories, which keeps them from drifting.

Rejected: writing the views, filters and search again in TypeScript (two sets of rules), and encrypting single columns while the server keeps sorting and filtering (it leaks order, equality and structure).

### What the Server Stores

An encrypted account has rows in `sealed_records`: kind, id, version, key id, the sealed content, and the time of change. Everything else, including which project a task is in, is inside the sealed content. The kind, the id and the version are also bound to the content, so a record that was swapped or rolled back does not open.

- A device pulls the records after the last sequence number it has, and pushes batches. A batch names the version each record had. If one of them changed, the whole batch is refused with a conflict, and the device pulls and repeats the edit.
- The change stream tells other devices to pull. It carries no content.
- The server refuses records that are not sealed under the account's current key, and refuses every plaintext planning route for the account (`ENCRYPTION_REQUIRED`).
- Files use RSAuth's chunked format. Their names are in the sealed records.

### Where Each Feature Runs

| Feature | Encrypted account |
| --- | --- |
| Goals, projects, tasks, fields, views, dependencies, comments, status updates, activity | on the device |
| Search, filters, progress, schedule warnings | on the device |
| Daily progress samples, new iterations | on the device, when it opens |
| Attachments | sealed on the device; the server stores bytes and enforces the size limits |
| Assistant | the device builds the context and sends it with the question; the answer is stored sealed |
| Sharing | with a key per shared goal or project, wrapped for each member, once RSAuth has group keys; refused until then |
| Notifications | none, because the server cannot read who is mentioned; they return with sharing |
| MCP | off; the server cannot read the records |
| Taskies link on the server | off; both apps would need the same key |
| Backups by the server | off; the device exports instead |

Questions sent to the assistant are read by the AI provider the owner configured. The settings page says so.

### Turning On, Turning Off, Replacing the Key

Each is a sequence of repeatable steps that any unlocked device can continue. Data is deleted only by the last step, in one transaction, after the server counted that the other copy is complete.

1. **On**: create the vault with a recovery key, which freezes the plaintext. Download it, seal it, upload it. Finish: the server compares the counts and the change number, then deletes the plaintext with its search index, activity and assistant history.
2. **Off**: freeze the sealed records, upload the plaintext, disable the vault, delete the sealed records.
3. **Replace**: rotate the vault, then seal every record again under the new key. Files keep the key they were written with, which the vault retires but keeps.

Encryption is off by default. Without a recovery key it cannot be turned on. Losing every way to unlock loses the data, and the page says that before it starts.

### The Key on the Device

The browser keeps the key in memory, so a reload asks to unlock again. **Stay Unlocked on This Device** stores it in IndexedDB under a key that the browser does not export. Sealed records are cached in IndexedDB, so only changes are downloaded.

## Consequences

### Positive

- An encrypted account has the same screens, rules and errors.
- A copy of the database shows only how many records of which kind changed when.

### Negative

- The first open on a device downloads and opens every record, and all of them stay in memory.
- A new query must be written twice: in SQL and over the in-memory records. The shared API tests catch a difference.
- The server still learns kinds, sizes, counts and times of change, and serves the code that the browser runs. Someone who controls the server can serve other code.
