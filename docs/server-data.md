# Data on the Server

Milestones stores planning records and attached files as encrypted envelopes for every account. The same record schema is used when the server holds a vault key and when only the person’s devices hold one.

| Data | How the installation stores it |
| --- | --- |
| Goals, projects, tasks, dependencies, labels, fields, views, comments, status, activity details and assistant history | Account or sharing-space ciphertext |
| Attachment names, document metadata and file keys | Account or sharing-space ciphertext |
| Attachment contents | File ciphertext |
| Record IDs and kinds, ordering and revision metadata used for sync, timestamps, account IDs, space IDs, and membership roles | Readable operational metadata |
| Account display names and server copies of account keys | Sealed by RSAuth under the server’s configuration key |
| Undo details for hosted AI actions, audit peer addresses, and pending invitation handles | Sealed by RSAuth for the corresponding account and row |
| Audit outcomes, sign-in state, public identity keys and service settings needed to enforce access | Server-readable metadata |

Each live goal and project has a space, including when it is private. The server can count those spaces, see which goal contains a project, see which space contains each record, and see when records change. Titles and contents stay encrypted.

## When a Server Opens an Account

Accounts default to **The server can open my data**. RSAuth can give a signed-in device its key and can open a key for a bounded, authorized server job. The job uses the device planning engine and holds the key only for the job. See [Connect an AI Client Over MCP](./mcp.md) for the applicable access rules.

The **Only my devices can open it** setting removes the server slot and renews the account and sharing keys. An authorized member who can open a shared space may already have read its contents. A server that delivers a browser app can also change the code it sends. Use a server and application delivery channel you trust.

## Installation Backups

Back up the database, ciphertext attachment volume, and the server configuration needed to restore them. Keep `AUTH_ENCRYPTION_KEY` in a separate secret backup. An archive exported from Settings is made on the device and is separate from an installation backup. [Homelab Deployment](./deployment-container.md) covers the operator workflow.

A start over removes the account’s vault and its dependent records, queues deletion of its stored files and owned sharing groups, and leaves other accounts’ data intact. Existing installation backups retain the data they contained when made. Manage their retention independently.
