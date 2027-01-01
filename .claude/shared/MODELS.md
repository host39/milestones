# Models and Tokens

Every agent manages its token use on every task. Choose the least expensive option that can finish the task well, and judge cost per finished task. A cheap attempt that fails and is redone costs both. Honor the owner's explicit model or effort selection.

## Model Choice

Use deterministic tools for routine operations. Match the reasoning effort to the work and revisit it when uncertainty or consequences change.

| Work | Starting point when available |
| --- | --- |
| Formatting, autofixable lints, code generation | A command, no model |
| Mechanical edits with an exact check | Haiku, Luna or an equivalent small model, low effort |
| Bounded implementation, routine tests and documentation | Sonnet or Sol, medium effort |
| Difficult planning, integration, security, migrations or concurrency | Opus or Astra, high effort |
| A problem the strongest default tier failed twice, or a decision that is expensive to reverse | Fable, high effort, escalation only |

Choose guidance for the active runtime. In Claude, use [Claude model routing](../skills/claude-model-routing/SKILL.md) for Haiku, Sonnet, Opus and Fable, and [Claude efficiency](../skills/claude-efficiency/SKILL.md) to keep usage low in long sessions and delegated work. In Codex, use [Codex model routing](../skills/codex-model-routing/SKILL.md) for Luna, Sol, Terra and Astra. For any other runtime, match the table to its available models.

Mythos can never be triggered automatically, and a human must select it manually.

Three kinds of work have their own starting point. Shaping an idea is led by the largest model that the owner selected. Research across many sources goes to Opus, where the version before the newest one is enough. A security sweep for known defects needs only the middle tier, while every other security work stays at Opus or above.

Use current available versions. If the lead model is fixed, apply this guidance when delegating supported work. Reuse workers for substantial workstreams and report only models actually used.

## Token Habits

- Every turn re-reads the whole context, so keep it small. Read the excerpts a step needs, not whole files or directories, and search before reading.
- Trim command output before it enters the context, such as the tail of a build log or a short message format, and read the full output only for the failing step.
- Reuse what the conversation already established. Do not re-read unchanged files, re-derive settled facts or re-run checks that passed with no change since.
- Run free fixes first, such as formatters and autofixing linters, before any model looks at what remains.
- Hand fix loops, broad searches and other fan-out to a small worker with a short brief, so the expensive context gets one short report instead of every intermediate dump.
- Delegate only when the brief costs less than doing the work. Give each worker the outcome, the exact files, the interfaces to keep, the pattern to copy, what it may do and test, the check that says done, when to stop and a word limit for its report.
- Keep at most two workers running at once unless the owner allows more, and never give two workers the same files.
- Write reports and replies that lead with the result and stop. Leave out replays of the work and lists of options you will not pursue.
