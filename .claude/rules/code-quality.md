# Code Quality

Write every change as code a reviewer would score high: correct, idiomatic, nothing unnecessary, and fast enough. Passing the linters is the floor, not the bar.

- **Names.** Short (1 to 3 words, 4 at most), whole words, no invented abbreviations, no `From` / `Of` connectors in function names, no type suffixes, each language's casing. Let the module and types carry the context. Never rename contract-bound names (JSON fields, DB columns, env vars, route params) without changing every producer and consumer.
- **Idiomatic.** Write each language the way its experienced users do, and follow the patterns the repo already uses for the same job.
- **Nothing unnecessary.** No variable, line, branch, parameter, wrapper, option, or comment that changes nothing.
- **Performance.** Right data structure first; no N+1 queries, needless clones, or blocking work on async executors.

Detail and examples, read when writing or reviewing code in that area:

- `.claude/skills/code-quality/naming.md`: the full naming rules.
- `.claude/skills/code-quality/examples/`: good and bad pairs for Rust and TypeScript.
- `.claude/skills/code-quality/cleanup.md`: dead code, duplication, stale docs, and leftovers.
- `/code-quality` (`.claude/skills/code-quality/SKILL.md`): the full pass over a repo or an area.
