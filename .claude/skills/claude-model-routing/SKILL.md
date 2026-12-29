---
name: claude-model-routing
description: Choose a Claude model and effort for the main session, a subagent or a review, and keep token use low. Use when planning, delegating or reviewing work in Claude.
---

# Claude Model Routing

Apply this skill when the task runs in Claude and model choice or token cost matters. It extends [models and tokens](../../shared/MODELS.md). Honor the owner's explicit model or effort selection. Use the newest available version of each family, and check current prices with the runtime's API reference before quoting them.

## Tiers

| Tier | Agent `model` and `effort` | Give it |
| --- | --- | --- |
| Tools | None | Anything a command does deterministically, such as formatting, autofixable lints, regenerating bindings and fixtures |
| Haiku | `haiku`, `low` | Mechanical work with an oracle, meaning a command that says pass or fail. Compile, lint and test fix loops, renames and file moves, fixture and snapshot updates, boilerplate copied from a named example, running a suite and summarizing failures, finding files with a read-only search agent |
| Sonnet | `sonnet`, `medium` | Well-specified work that follows an existing pattern against fixed types. Repositories, routes and display-only screens, tests written from a spec, docs and changelogs, low-risk diff reviews, CI changes their own run proves, searches that need judgment |
| Opus | `opus`, `high` | The plan, interfaces, contracts and core logic. Security, authentication, secrets, data isolation, migrations, concurrency and protocol adapters. Integration, non-obvious failures, high-risk reviews and the final verdict. Usually the main session |
| Fable | `fable`, `high` | Escalation only. A problem Opus failed twice, a decision that is expensive to reverse such as a schema, public API or security model, or the strongest final review when the owner asks for it |

Pass `model` and `effort` on every subagent call, so a worker never inherits an expensive default by accident.

## Picking a Tier

1. Start at the cheapest tier that could finish the task.
2. Raise it one tier for each condition that holds. The task touches a high-risk area. The brief leaves real decisions open. No command can check the result. A mistake would be expensive to find later.
3. Use Haiku only with an oracle and no design decision, and never in a high-risk area, however mechanical the edit looks.
4. Interfaces, high-risk code and the final verdict never go below Opus.
5. When a tier fails a kind of task twice, route that kind one tier higher for the rest of the work.
6. When unsure between two tiers, take the higher one.
7. A reviewer is never a lower tier than the author, except for docs and styling.

## Delegation

Work alone when the change is small or writing the brief takes longer than doing it. Otherwise the main session keeps the plan, writes the types, signatures and tests that fix each interface, and hands the bodies to workers. A worker that fills a body against fixed signatures cannot take a design decision by accident, which makes a cheap tier safe.

Brief every worker with this template. The brief is all it knows.

```text
Goal: <one sentence>.
Read: <exact files and sections>. Copy the pattern in <example file>.
Fixed: <types, signatures, tests and files you must not change>.
Do: <steps>.
Done when: <commands> pass.
Never: change a public signature or a test's expectation, touch files outside the list,
  silence an error or lint instead of fixing it, skip a test or loosen a check.
If blocked: stop and report the first error verbatim (at most 20 lines) and what you
  tried. Do not guess at design.
Report: files changed, commands run with pass or fail, anything left. Under 150 words.
```

## Fix Loops

1. Run the free fixes first, then measure the remaining errors in short form with the tail of the output.
2. Fix it yourself only when one or two errors remain and the fix is obvious from that output.
3. Otherwise hand the loop to a Haiku worker with the brief above and three rounds at most. It fixes mechanical errors and reports design errors back verbatim.
4. Escalate one tier with the worker's report and brief attached, never as a blank restart. Haiku goes to Sonnet, Sonnet to the main session, and the main session to Fable once. If Fable also fails, ask the owner and keep working on everything that does not depend on the answer.
5. Read the worker's diff where it touches logic or a signature, and revert anything on its Never list. Never escalate by loosening the check.

## Report

End delegated work with the tier each task used, any escalations and the check results, and say which tier did most of the work.
