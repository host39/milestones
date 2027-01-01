# Evidence for the Claude Efficiency Rules

Read when revising the skill or investigating unexpectedly high usage. The operating instructions are self-contained. Checked on 2027-01-01. Commands, defaults and cache lifetimes change between releases, so confirm them before relying on a detail.

| Question | Finding and decision |
| --- | --- |
| Where does usage go? | [Claude Code costs](https://code.claude.com/docs/en/costs) says cost scales with context size, and that long contexts, cache misses, subagents, scheduled tasks and idle check-ins raise it. A short question in an old session still draws usage for the whole conversation. |
| What breaks the prompt cache? | [Prompt caching in Claude Code](https://code.claude.com/docs/en/prompt-caching) lists model and speed switches, effort changes on older models, upfront MCP tool changes, compaction and upgrades. Skills, rewinding, file edits and permission mode changes keep it. On Fable 5.1, Opus 5.5, Sonnet 5.5, Haiku 5.5 and later an effort change keeps the cache with a subscription or API key. |
| How long does the cache last? | The same page gives one hour to the main conversation on a subscription within plan limits, and five minutes to subagents, API keys and usage credits. A longer lifetime costs more per write, so the defaults stay. |
| Should a session be cleared or compacted? | The [session habits](https://claude.com/resources/articles/maximizing-the-value-of-your-claude-code-sessions) advise clearing between tasks, rewinding instead of correcting and compacting before a break. Compaction is itself a large request, and far larger once the cache is cold. |
| What loads at the start? | [Claude Code costs](https://code.claude.com/docs/en/costs#reduce-token-usage) advises a `CLAUDE.md` under 200 lines, skills for single workflows and command line tools over MCP servers. MCP tool definitions are deferred by default, so an unused server costs less than before but not nothing. |
| Which effort? | [Model configuration](https://code.claude.com/docs/en/model-config) describes each level and gives `medium` as the default on the current Opus and Sonnet. It warns that `max` can overthink. |
| Do extra agents save tokens? | Each subagent sends requests of its own, and [agent teams](https://code.claude.com/docs/en/costs#agent-team-token-costs) use about seven times the tokens of one session when teammates plan. [Anthropic's research system](https://www.anthropic.com/engineering/multi-agent-research-system) measured about four times chat usage for one agent and fifteen times for many, and found most coding tasks poorly suited to splitting. |
| Can more context hurt quality? | [Context engineering](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents) describes recall falling as the window fills, and recommends loading on demand, notes outside the context and condensed subagent reports. |

## Applications That Call the API

These rules are for development sessions. For code that calls Claude, measure `usage` first, then apply [prompt caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) with stable content first, batches for work that can wait, clearing of old tool results and a lower effort or smaller model only where an evaluation holds.

## Compare Like Work

Record model, effort, workers, retries and final checks when they are visible. Compare usage per accepted outcome with review findings and regressions. A change that saves tokens but adds rework is a failure. Avoid spending a second run only to benchmark the first.
