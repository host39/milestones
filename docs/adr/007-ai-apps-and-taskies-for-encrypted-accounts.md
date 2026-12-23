# ADR-007: AI Apps and Taskies for Encrypted Accounts

## Status

Accepted

## Context

MCP and the Taskies link run on the server, which cannot read an encrypted account ([ADR-006](./006-end-to-end-encryption.md)). Both are off for these accounts ([#250](https://github.com/host39/milestones/issues/250)). Turning them on moves the work to a device that has to be on and unlocked.

Some AI clients also start only local programs that speak MCP over stdin and stdout, also for accounts without encryption ([#16](https://github.com/host39/milestones/issues/16)).

## Decision

### One Local Program for AI Apps

`apps/mcp` builds `milestones-mcp`. The AI client starts it on the person's computer and speaks MCP over stdio.

| Account | What the program does |
| --- | --- |
| Without encryption | Passes each message on to `POST /mcp` with a personal access token |
| Encrypted | Runs the tools itself, on records that it opens with the key of the account |

For an encrypted account it is one more unlocked device. It uses `packages/client` for keys, synchronization and files, `packages/device` for the records, and `packages/tools` for the tools and the protocol, so the rules of the web app and of `/mcp` hold here too. It reads the changes of other devices before each call and sends its own sealed. A tool is one change: it arrives as a whole or not at all.

What the server decides and records for `/mcp`, the program decides and records on the computer. The server could otherwise widen a grant without anyone noticing.

| | `/mcp` | Encrypted account |
| --- | --- | --- |
| Opt-in | a setting of the account, off by default | signing in to the program |
| Write access, destructive tools, selected projects | token scope and account settings | chosen when signing in, kept with the key |
| Projects kept out of the Assistant | left out | left out |
| Requests per minute | 120 | 120 |
| Log of changes and undo | in the database | in a file on the computer. The data for an undo is sealed with the key of the account |

The session, the key and what the engine remembers of the server (see "A Server That Lies" in [ADR-006](006-end-to-end-encryption.md)) are in the secret store of the operating system. A private file is possible for computers without one. The program refuses to work when the server suddenly says that the account is not encrypted, serves an older vault, or has another key. The person has to confirm in a terminal that encryption was turned off or that a backup was restored. This memory is bound to the server address and the typed username, not to an ID that the server sends, and outlives signing out.

Everything that a tool returns goes to the AI client and the company behind it. That is the purpose of the program, and the guide says so. The server learns nothing new.

### The Taskies Link Stays Off

A link needs one program that opens both accounts at the same time. Taskies devices start every sync and call the Milestones server, which merges the two sides under a lock on the database. For encrypted accounts that merge would have to move into the Taskies apps, with the keys of Milestones in them, and two devices could merge the same task at the same time.

An AI app that is connected to both programs can already copy tasks between the accounts when asked. We take this up again when someone needs a permanent link.

### Rejected

- **Tools in the desktop app.** AI clients start a program and talk to it, and the app would have to be open. The desktop app also has no engine of its own: its web page does the work.
- **A hosted program with keys.** The keys would leave the person's computer, which is what encryption is there to prevent.
- **The log on the server.** It would show the server which tool changed which record, and the undo data would need another sealed store.

## Consequences

### Positive

- Local AI clients work with every account, with the same tools.
- The server keeps knowing as little as before.

### Negative

- Hosted AI clients, such as those in a browser or on a phone, cannot reach an encrypted account.
- The program downloads and opens the whole account at each start and keeps it in memory.
- The settings page shows neither the grants nor the changes of this program. Its own commands do.
- The first sign-in on a computer has to believe the server when it says that an account is not encrypted. The person sees which of the two it is, because only an encrypted account asks for the passphrase.
- Accounts without a password cannot use it with encryption yet, because it signs in with one.
