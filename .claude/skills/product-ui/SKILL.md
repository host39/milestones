---
name: product-ui
description: Deliver a first usable web, PWA or native flow and apply the owner's product, accessibility and brand preferences.
---

# Product UI

Check [platform scope](../ship-change/PLATFORMS.md) before starting a client. Read the approved design issue, user feedback, screenshots and local UI rules. Preserve the product's own identity and established components. Treat references as design direction. Verify the requested interaction and information hierarchy. Keep temporary mockups outside the shipping branch and track cleanup when needed.

## Interaction

- Use short Title Case labels and the product title helper. Keep the navigation hierarchy clear. Remove repeated headings, placeholder controls, redundant banners and explanatory copy that repeats the UI. Group account actions near the account identity. Use consistent focus, hover and selected states. Reserve link styling for links.
- Make visible actions work end to end. For boards and timelines test a real move, persistence after reload and a rejected move. Provide keyboard and touch alternatives where relevant. Preserve chosen filters, sort, layout and account scope through refreshes.
- Handle initial loading, empty, offline, denied, conflict and recovery states. Distinguish pending edits from saved data. Prevent stale responses from another account appearing. Keep connection status and disconnect controls visible where appropriate. Hide unconfigured features.
- On small screens verify readable long names, back navigation, accessible touch targets and text scaling. Support refresh, search history controls and file previews when requested. Use shared CSS utilities and design tokens. Bundle assets locally.

## Prove the First Version

Prioritize web and PWA when they are the active surfaces. Use existing mocks for rapid edits, then check the production build and representative real API path. Exercise keyboard navigation, accessible names, responsive layout and the reported regression. For Android use the requested build and a short critical-flow check where a device is available. Reserve additional native tooling, store packaging and deferred platforms for explicit scope. Batch feedback after owner testing.

Use the target's approved spelling, assets and licenses. For requested brand work follow the [brand kit workflow](../brand-kit-workflow/SKILL.md) and applicable project notes.
