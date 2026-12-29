---
name: code-quality
description: The code, naming, architecture, performance and language rules for every software change. Use before writing or changing code. The review skill checks against the same rules.
---

# Code Quality

This folder is the one home of the rules for good code. The skills that write code follow them, and the skills that review code check against them, so both agree on what is right. Write correct, idiomatic code for the requested behavior. Extend the existing entry point and follow the project's structure.

## Read What the Change Needs

| When the change | Read |
| --- | --- |
| Touches any code | This page, [naming](NAMING.md) and the file of its stack below |
| Adds a package, dependency, port, service or handler, or moves code | [Architecture](ARCHITECTURE.md) |
| Touches a contract, stored data, an error path, a job, a setting or a test | [Engineering](ENGINEERING.md) |
| Adds or changes a query, a list, a file transfer, a job, a call to another system or something that runs at the start | [Performance](PERFORMANCE.md) |
| Removes or replaces code, or changes a contract, a schema or a version | [Cleanup](CLEANUP.md) and [compatibility](COMPATIBILITY.md) |
| Touches a trust boundary | [Security while writing code](../security-check/SKILL.md#while-writing-code) |

## Pick the Stack

Each file names the exact format, lint, type and test commands, the rules that are special to the stack and what makes each one fail. The examples show a bad and a good version of the same code.

| Stack | Rules and commands | Examples |
| --- | --- | --- |
| Rust with axum and sqlx | [RUST](stacks/RUST.md) | [Rust](examples/RUST.md) |
| Node with TypeScript, Hono and Drizzle | [NODE](stacks/NODE.md) | [TypeScript](examples/TYPESCRIPT.md) |
| React with TypeScript | [REACT](stacks/REACT.md), and NODE for the language | [TypeScript](examples/TYPESCRIPT.md) |
| Flutter and Dart | [FLUTTER](stacks/FLUTTER.md) | [Dart](examples/DART.md) |
| Tauri 2 | [TAURI](stacks/TAURI.md), and RUST for the language | [Rust](examples/RUST.md) |
| Go | [GO](stacks/GO.md) | [Go](examples/GO.md) |

For Markdown use the repository's Markdownlint script, and for shell scripts `shellcheck`. To add a language, add one file in stacks, one in examples where code helps, and a line to this table.

## Let Tools Decide

Run the formatter and the linter of the stack before you look at the code yourself. Passing them is the floor and not the goal. Never judge by eye what a tool can check, and never write a finding that a formatter would fix. The commands in the target's own guide win over the ones here. When the target lacks a check that a stack file names, use the command if it runs without new configuration, and say so. Do not add tools to a project without asking.

Confirm that each tool covers the intended files. A rule that is only a warning never stops a build. Prove that a custom lint or boundary rule can fail, because a wrong option is accepted without a word. In Biome, for example, `noRestrictedImports` with `./*` under `paths` matches only that exact text and reports nothing. It works as `"patterns": [{ "group": ["./**", "../**"] }]`, and with a single `*` it misses deeper folders.

## Rules for Every Change

| Rule | Fails when |
| --- | --- |
| **QLT-01** Add nothing that changes nothing. | A variable, parameter, branch, wrapper, option, dependency or comment can go and the behavior and clarity stay the same. |
| **QLT-02** Reuse what exists. | The repository already has a helper, type or component for this, or two copies of the same steps now have to change together. |
| **QLT-03** Keep the control flow simple. Return early, keep the main path on the left, and choose the data structure that fits. | A reader has to track three nested conditions, or a list is searched where a map belongs. |
| **QLT-04** Use the types and idioms of the language, before cleverness and before habits of another language. | The language or its standard library has a common form for this, and the code writes its own. |
| **QLT-05** Look like the code next to it. | A sibling solves the same thing in another way, breaks no rule here, and the change gives no reason. |
| **QLT-06** [Omit comments by default](#code-comments). | A comment repeats the code, adds no useful context or gives an outdated reason. |
| **QLT-07** Exceptions to a lint are narrow and carry their reason. | A suppression has no reason, or covers more than one line or item. |
| **QLT-08** Keep the diff to its purpose. | It has unrelated formatting, renames or rewrites. |

Speed has rules of its own. Follow the [performance checks](PERFORMANCE.md) that fit the change, and measure before you add complexity for speed.

## Code Comments

Most code needs no comment. First try a clearer name or simpler control flow. If a reader would still miss an important reason, leave one short comment beside the decision. Explain the business rule, hidden constraint or surprising dependency that makes the code necessary. When control passes between callbacks or files, explain the one connection a reader might miss. Skip step-by-step narration.

For example, above `expiresAt <= now`, omit `// Check whether the hold has expired`. If the boundary matters for settlement, a useful comment is `// Settlement takes ownership at the exact expiry instant.`

Before submitting, read the changed code without each new comment. If nothing important is lost, delete the comment. Keep required documentation, safety notes and tool directives.

## Review

[Review a project](../review-project/SKILL.md) says how a pull request or a repository is judged against these rules. A rule fails only on its own condition. Taste is not a finding.
