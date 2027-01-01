---
name: claude-efficiency
description: Use for token-conscious Claude Code development, especially long sessions, ticket queues, several project chats, delegation, debugging and review. Preserve the requested scope and quality.
---

# Claude Efficiency

Optimize usage per verified outcome, including retries, reviewers and workers. Keep the owner's choices, permissions, acceptance criteria and required checks intact. Pick models with [Claude model routing](../claude-model-routing/SKILL.md).

Every request resends the whole context, and each batch of tool results is another request. Savings come from a small context, an unbroken prompt cache and fewer wasted turns.

## Keep the Context Small

- Search for the symbol or file, then read the lines the step needs. Name exact paths. Attach a file once.
- Trim output before it enters the context. Use quiet flags, filter for the failing names and read a full log only when the cause is unclear. Preserve the exit status.
- Prefer a command line tool such as `gh` to an MCP server that does the same job. Request only the fields needed.
- Keep `CLAUDE.md` under 200 lines with what every task needs. Move the steps of one workflow into a skill, which loads only when used.
- Write state that must survive, such as the branch, checks, blockers and next action, where a new session can read it. Verify live state on resume.

## Keep the Prompt Cache

The cache matches the start of a request exactly, and each model has its own.

- Settle the model, effort, speed and MCP servers at the start of a session or right after clearing it. A switch of model or speed rereads everything. Some models reread everything on an effort change too.
- A skill or command that sets its own `model` is a model switch. Run it in a subagent instead.
- The cache expires when a session is idle, after an hour in the main conversation on a subscription within its limits, and after five minutes on an API key, on usage credits and in subagents. Avoid leaving a large context to go cold and then continuing it.
- Every wake of a session rereads its context. Wait for a notification instead of polling, and give a recurring task a short session of its own.

## Choose Effort and Avoid Rework

- Thinking is billed as output. Use `low` for small changes that the owner reviews at once, `medium` for clearly scoped work and `high` where verification matters, such as a bug in existing code. Use `xhigh` or `max` only for a hard problem where the gain was seen.
- Settle unclear scope before a large change, and give the task a check it can run on itself.
- Before retrying, change the hypothesis or gather new evidence.

## Delegate With a Reason

- Stay in one session for a small edit, serial debugging, a CI wait or work that shares the same files.
- Use a subagent to keep noisy output out of the main context, or for an independent review. It starts with an empty cache and rereads files, so count the briefing and the duplicate reads.
- Set `model` and `effort` on every subagent, or it inherits the expensive ones. A fork reuses the parent's cache but carries its whole context and model.
- Ask for a short report with locations, proof and blockers. Parallel agents and agent teams multiply usage, so keep at most two workers unless the owner allows more.

## What Only the Owner Can Do

An agent cannot run these commands. Suggest the one that fits, once, when it would matter.

| Moment | Command |
| --- | --- |
| A new, unrelated task | `/clear`, which costs nothing. `/rename` first keeps the old session easy to resume |
| A wrong turn | `/rewind`, which returns to an already cached point |
| A long task at a natural break, or before leaving | `/compact` with what to keep, while the cache is warm |
| Usage is higher than expected | `/usage` for what counts against the limit and `/context` for what is loaded |
| Unused tools | `/mcp` to turn their servers off |

## Check the Result

Compare similar finished tasks, including rework and quality failures. Never promise a fixed saving or infer it from a shared percentage.

The evidence behind these rules is in [research notes](RESEARCH.md), which stay closed during normal work.
