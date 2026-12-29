---
name: codex-model-routing
description: Choose an available OpenAI model and reasoning effort for Codex orchestration, delegation or review.
---

# Codex Model Routing

Apply this skill when the task runs in Codex and model choice matters. Honor the owner's explicit model or effort selection. Check the current runtime catalog, such as `list_agent_models`, before selecting an override. Use the newest supported version of the chosen family in that catalog. The IDs below are examples from the Codex catalog and may change.

| Family | Example available ID | Starting effort | Use |
| --- | --- | --- | --- |
| Luna | `gpt-6-luna` | Low | Bounded mechanical work with a clear check, such as a rename, fixture update or summarizing a known test failure |
| Sol | `gpt-6.2-sol` | Medium | Default for scoped implementation, ordinary debugging, tests and integration with established contracts |
| Terra | `gpt-6.1-terra` | Low or medium | Visual understanding and computer use, such as checking screenshots and verifying a browser or desktop flow |
| Astra | `gpt-6.3-astra` | High | Difficult planning, architecture, cross-component failures, consequential security review, migrations and concurrency |

1. Use deterministic tools for mechanical steps when they can do the job. Delegate only a substantial workstream, and reuse its worker through corrections and checks.
2. Pick the family that matches the work. Use Terra when the main task is inspecting or operating a UI. Use Sol for routine code behind that UI or Astra for an ambiguous design or integration problem.
3. Increase effort or choose Astra when the uncertainty or consequences justify it. Carry over the brief, verified results and the exact blocker. Use Sol or Luna for bounded follow-through once the hard decision is settled.
4. If the selected model or effort is unavailable, choose the closest supported option for the work. If the main session's model is fixed, apply the selection only through supported delegation or tell the owner when a session-level switch would help. Report the model actually used when the runtime can verify it.
