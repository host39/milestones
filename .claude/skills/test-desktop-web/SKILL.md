---
name: test-desktop-web
description: Manually walk through every desktop web screen, fix visible UX issues, and verify that user data survives realistic workflows before mobile testing.
---

# Test Desktop Web

Run this pass first when the owner asks for hands-on app testing or desktop and mobile coverage. Open the running app in a desktop browser and use it as a person would. Click through each screen and its reachable controls, watch transitions and read the feedback. Use [product UI](../product-ui/SKILL.md) for interaction standards. Confirm the build, routes, user roles and supported integrations.

The owner can start both passes with this request.

```text
Follow .claude/skills/test-desktop-web/SKILL.md for <REPOSITORY_URL>, then test the mobile screens. Fix issues in scope and revisit the affected screens. Report what passed, what you fixed and what remains blocked or unverified.
```

## Prepare a Repeatable Run

- Test the production build against an isolated backend when available. Create disposable accounts, databases and storage. Seed through normal product entry points for the flows under test. Seed larger fixtures when useful and record how to reset them. Never run destructive checks against production or personal data.
- Inventory screens from routing, navigation, settings and role-based entry points. Include nested settings, deep links, dialogs, sidebars and hidden or conditional actions. For each item record the role, fixture, expected result and outcome.
- Use empty, ordinary and dense data. Include long and multilingual text, rich or multiline notes, optional fields, nested records, edge dates and supported file types. Choose combinations that cross ownership, lifecycle and storage boundaries. Add focused combinations around prior regressions.

## Plan Meaningful Combinations

- Use the screen inventory as a coverage matrix. For each distinct screen and role, list its reachable controls, relevant data and UI states, the scenarios chosen, the expected result and the evidence. Cover every reachable control at least once in a role and state where it applies.
- Combine conditions when they can change what is visible, what an action does or whether the result persists. Pair relevant roles and permissions, empty and dense fixtures, linked controls, supported themes and layouts, and request outcomes. Include applicable sequences such as filter then sort then paginate, edit then fail then retry, open a dialog then cancel or submit, and change a record then reload or sync. Try the opposite order when it can change the outcome.
- Prioritize combinations around critical flows, conditional controls, shared components that behave differently across screens and past regressions. Use representative values where behavior is equivalent. Record important untested combinations and why they were skipped.

## Use Source Review to Find What to Exercise

- Read route definitions, shared layouts and components. Look for route loaders, Suspense fallbacks or framework equivalents, error boundaries, empty states and conditional rendering. Map them to screens and the conditions that make them visible.
- Compare shared and screen-specific implementations of forms, menus, overlays and feedback. Look for mismatched spacing, controls that render before their fields, and inconsistent loading or recovery patterns. Use the source findings to drive deliberate browser checks, such as a slow first load or a failed request.

## Exercise Every Screen in Scope

| Area | Verify |
| --- | --- |
| Navigation | Direct links, reload, back and forward, route changes, scroll reset or deliberate restoration, focus and selected state. |
| Controls | Buttons, links, menus, filters, sort, search, keyboard shortcuts, drag and drop and keyboard alternatives. Follow each action through to its result. Check disabled actions, confirmation, cancel and undo. |
| Forms and overlays | Create, edit, quick entry, submit, Escape, focus return, form defaults, validation, unsaved edits and duplicate submits. Fields and actions appear together when a form opens. |
| UI states | Normal, empty, loading, saving, success, offline, timeout, denied, error and recovery wherever applicable. Throttle a request to catch partial forms, layout jumps, flashes and stale content. Busy states stay legible and retries preserve input where supported. |
| Presentation | Compare spacing, typography, labels, icons and control hierarchy across screens. Check alignment, long content, scrolling, dense data, light and dark themes where supported, accessible names, contrast and keyboard focus. |
| Settings and integrations | Sign-in, sign-out, expired sessions, account switching, settings persistence, sync toggles and supported providers. Verify enabled, disabled and failed modes. Use deterministic stubs for unavailable services, such as an AI provider, and label the result as mocked. |

During the pass, inspect unexpected browser console errors and network failures. Check that failed requests produce the expected UI state and that a successful response leads to the expected saved result.

### Judge Whether the Screen Is Easy to Use

- Start with what a person came to do. From the screen alone, check whether they can find the primary action, predict what it will do and tell whether it succeeded. Give common actions appropriate prominence and make their placement and labels consistent across related screens. Use judgment about the workflow and flag friction even when the action technically works.
- Click the visible controls with a pointer. Check that the usable hit area matches what looks clickable, there is room between adjacent actions, and overlays or sticky elements do not intercept clicks. Verify keyboard activation and visible focus where applicable.
- Where moving or reordering is part of the workflow, perform the drag. Check that users can tell what can move, where it can land and what changed after dropping it. Try relevant destinations, a canceled or invalid drop and scrolling during the drag. Verify the supported alternative to dragging and that a saved move survives reload.
- Check contrast between text, icons, controls, focus indicators and backgrounds in the supported themes and states. Measure questionable contrast against the project's accessibility standard. Pair color cues with labels, icons or another visible indication. Check that the visual hierarchy, spacing and feedback fit the task on the page.

Fix issues within scope and walk the flow again in the browser. Compare similar screens after shared changes. For example, compare Create and Edit forms, or the loading and error states across settings pages. Recheck the transition as well as the settled screen.

## Prove That Data Survives

1. Capture the expected records before acting. Follow the normal UI and check the same IDs and relevant fields after the action, reload and reopen. When a server owns the data, verify the expected server state or read it from a second client. Include unrelated records that must be preserved and only the expected deletions.
2. Exercise meaningful operation sequences. Create, edit, move, complete, restore, undo and delete where supported. For recurrence, verify the next occurrence, date and time, and what appears in each supported list and calendar view. Include time-zone or daylight-saving boundaries when applicable. Check no missing or duplicate occurrences after retry, refresh and sync.
3. Exercise two tabs or devices and two accounts when supported. Use ordinary offline edits, reconnects, overlapping saves, retries and different sync orders. Verify convergence, account separation and visible conflict handling. Check that retries do not duplicate records and a remote change cannot silently erase an unrelated local field.
4. Test supported attachments through upload, reopen, preview or download and verify the bytes or checksum. Exercise failed and canceled transfers. Test backup and restore with disposable data, including merge or replace modes, interruption or invalid input, and rollback or undo when offered. Compare records, relationships and files before and after.
5. For sync or encryption features, use an isolated real API or a protocol-compatible test server where possible. Exercise normal enable, lock, unlock, reconnect and recovery paths, including a rejected credential. Verify preserved records and files and expected service-side state. Record which provider, server or feature remained mocked or unavailable.

### Review the Data Paths in Code

- Follow the actual UI actions through local state, persistence, the API, sync and file storage where applicable. Identify when a change is durable, when the UI reports success and what happens if a step fails or is interrupted.
- Review transaction boundaries, concurrent writes, retries, conflict handling and account ownership. Look for silent overwrites, lost updates, duplicate writes, partial restores and cleanup that can remove referenced records or files. Include migration and older data paths where relevant.
- Use the code review to pick browser scenarios. Pair steps that exercise different boundaries, such as an edit during sync, a reload after a failed save, or a restore that includes attachments. Recheck the relevant before-and-after data after each fix. Record code findings with file locations and distinguish which findings were reproduced in the browser.

## Close the Pass

- Capture a screenshot of every in-scope screen in a representative settled state. Also capture distinct dialogs, overlays, and applicable loading, empty, error and recovery states where the layout or feedback changes. Record the route, viewport, theme, state and build. Use short clips or traces for transitions when still images miss the behavior.
- Inspect the captures as a set. Compare related screens and their state variants against the app's design and shared components. Check visual hierarchy, spacing, alignment, typography, labels, contrast, overflow and whether loading and error feedback feel consistent. For a visual fix capture the same scenario before and after, then recheck neighboring screens that share the component. Redact private data and credentials before sharing.
- Record each check as passed, failed, blocked or not run. Give defects a minimal reproduction, expected and actual results, build, environment and evidence. Use the existing tracker when authorized. Identify which flows used a real backend or a mock.
- Start [mobile screen testing](../test-mobile-screens/SKILL.md) after the scoped desktop checks pass. Complete the main workflows and settings before declaring the desktop pass complete. Keep unresolved failures and coverage gaps visible. Report data preservation for the cases and fixtures actually verified.
