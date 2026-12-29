---
name: create-tickets
description: Turn docs/IDEA.md, docs/ARCHITECTURE.md and docs/ROADMAP.md into GitHub issues that an agent can build one by one. Ask for the mode, human-reviewed or autonomous, before filing. Use after the idea is shaped and before any code.
---

# Create Tickets

Read the three documents, find out how to build them and file the issues. This skill writes no code and changes no document. Opus or Sonnet is enough, because the hard decisions are already made.

The owner can start it with this request.

```text
Follow .claude/skills/create-tickets/SKILL.md for <REPOSITORY_URL>. The mode is <human-reviewed or autonomous>.
```

The [working agreement](../../DEVELOPMENT.md) and the target's own instructions apply together with this page.

## Ask for the Mode

A repository is built in one mode and never in a mix.

| Mode | Who merges | Ticket |
| --- | --- | --- |
| Human-reviewed | A person reads each pull request, after an AI review | Small enough to read in one sitting |
| Autonomous | The agent, after green checks and an AI review | Bigger, so that less time goes into waiting for CI |

The owner names the mode with the request. If it is missing, ask before you file anything. Never write the mode into a file, an issue or a label. The [build skill](../build-tickets/SKILL.md) gets it from the owner too.

## Read First

1. Read all three documents. If one is missing, look for an open pull request that adds it and ask the owner to merge that one. If there is none, stop and point to [shape an idea](../shape-idea/SKILL.md). If they leave a question open or contradict each other, ask the owner before you file the tickets that it touches. When no answer comes, file those tickets as `human-blocked`, with the question and your proposal in the first lines.
2. Read the code that exists. A step that already works needs no ticket.
3. Read all open and closed issues, every page, and the pull requests that mention them. Never file what is already filed, done or turned down. When an open issue covers part of a step, extend it with a comment or file only the rest.
4. Read [platform scope](../ship-change/PLATFORMS.md) and the [architecture rules](../code-quality/ARCHITECTURE.md).

## Cut the Work

A ticket is one complete change that leaves the product working and can be proven. It may be a part of the back end, a screen, a part of a feature or a whole small feature, whichever is best. Completeness comes before size.

| Changed lines, without tests and generated files | Human-reviewed | Autonomous |
| --- | --- | --- |
| Back end | Up to about 400 | About 150 to 800 |
| Web and apps | Up to about 600 | About 250 to 1,200 |
| Files | About 25 | No limit |
| Too big | When a reader loses the thread | Above about 1,500 |

- These are guides. Go over them when a split would leave something broken or half-done, and write the reason into the ticket.
- Tests belong to the change that they test. They never get a ticket of their own. Tests, generated files and code that a template brings do not count against the size.
- In human-reviewed mode, keep refactoring, formatting and dependency updates apart from features and fixes.
- In autonomous mode, one ticket may hold the back end and the web part of a small feature.
- Split a big step by layer or by feature slice, so that each part works alone.
- More than eight steps, or two results in one title, means two tickets.
- Do not file "verify everything" or "polish" tickets. A check that needs a real device or a live server gets its own ticket with an exact list. Label it `human-blocked` when only the owner can run it.
- A step of the roadmap that waits for a decision of the owner becomes a `human-blocked` ticket with the question.

The numbers come from 230 merged pull requests of one project that was built in autonomous mode, and from [published advice on small changes](https://google.github.io/eng-practices/review/developer/small-cls.html) for the human-reviewed column. Adjust them when the project shows something else.

## Platforms

- File no iOS ticket, whatever the documents say.
- Linux is the default desktop app. When the idea includes a desktop app, macOS and Windows get one approval ticket each, labelled `human-blocked`. It says what the app would add, what it needs and what it costs to keep, and it holds no build steps.
- When the owner has approved a platform, file its work tickets and close the approval ticket with links to them.

## Write the Tickets

Write all tickets as local drafts first, in the [ticket format](TICKET.md). Then check the whole set.

1. Every step of the roadmap has a ticket, already works, or waits for the owner. Keep a small table that shows it, for your report.
2. Every ticket serves a step of the roadmap. Remove the ones that nobody asked for. Only the approval tickets for macOS and Windows need no step. When the architecture promises something that no step delivers, tell the owner and file nothing for it.
3. "Depends On" names every ticket that has to be merged first and has no circle. A ticket waits for a check by a person only when the result can change it, so that such a check does not stop everything after it. The order is the one of the roadmap. Inside a step, the back end comes first.
4. Each "Done When" can be proven by a test, a CI job or a command. In a ticket that only a person can finish, it is what they write on the issue.
5. A person who reads only the ticket and its links can build it.

File them in the order of their dependencies, so that "Depends On" can name real numbers. Then read each one back and compare it with the draft.

| Label | Use |
| --- | --- |
| `human-blocked` | Only a person may clear it. No agent starts the ticket before |
| `blocked` | It waits for something outside this set. The ticket names what lifts it |
| `backend`, `web`, `android`, `desktop` | The part of the product, one or two on each ticket. CI, setup and shared rules count as `backend` |

Create a missing label once. Use the labels that the repository already has when they mean the same.

## Finish

You are done when every step of the roadmap is covered and each filed ticket matches its draft. Give the owner the list in build order, the tickets that wait for them and the steps that you left out with the reason. If every step already has a ticket, say so and file nothing. Do not start to build.
