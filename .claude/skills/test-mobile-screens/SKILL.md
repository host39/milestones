---
name: test-mobile-screens
description: Manually walk through mobile screens at phone and tablet sizes in a browser after the desktop web pass succeeds.
---

# Test Mobile Screens

Start after the scoped [desktop web pass](../test-desktop-web/SKILL.md) succeeds. Reuse its screen inventory, baseline fixtures and expected results. Use the browser's responsive mode for a mobile screen pass. Read [platform scope](../ship-change/PLATFORMS.md) and the target's instructions for supported browsers and viewport sizes.

Review responsive breakpoints, mobile-only rendering branches, sizing and overflow rules, and mobile versions of shared loading and error states. Use what you find to pick viewport widths and transitions to verify in the browser.

Apply the [desktop usability standard](../test-desktop-web/SKILL.md#judge-whether-the-screen-is-easy-to-use) at mobile widths. Check that the main action is clear in the mobile layout and that tap targets are comfortably sized and spaced. Where touch drag is supported, try the actual gesture in browser touch emulation. Check that scrolling does not trigger a drag, that the destination and drop feedback stay visible, and that cancel leaves the item where it started. Exercise the visible move or reorder control if the mobile flow uses one.

## Plan Mobile Coverage

Extend the [desktop coverage matrix](../test-desktop-web/SKILL.md#plan-meaningful-combinations) with viewport, orientation, input mode and mobile-only states. Exercise every reachable mobile control at least once, including controls moved into menus, alternate layouts or touch gestures. Repeat actions across sizes and orientations when the layout, control or behavior changes.

Combine conditions that can affect the outcome. Examples include a narrow viewport with long text and an open menu, a form with the keyboard open and a failed submit, rotation with unsaved edits, and touch reordering in a long scrolling list. Cover distinct phone and tablet layouts and relevant breakpoints with representative cases. Record important combinations left untested and why.

## Start With Responsive Web

1. Test the same integrated build in a narrow supported phone viewport, a representative larger phone and any relevant breakpoint. Include tablet, landscape, text scaling and safe areas when supported. Record browser, viewport and input mode.
2. Visit every screen in the desktop inventory that is exposed on mobile, including settings and nested menus. Open mobile-only navigation, action sheets and full-screen overlays. Check spacing, labels, consistent controls, touch targets, wrapping, truncation, horizontal overflow, long forms and scroll containers. Verify that task or record actions remain discoverable without hover.
3. Exercise touch and mobile navigation. Test tap, swipe or drag where implemented, focus, back, close, cancel and scroll restoration. Where the environment exposes a software keyboard, verify that the active field and submit action remain reachable. Check date and time pickers, file selection and permissions where relevant. Check sticky headers and bottom actions against the keyboard and safe-area insets where observable.
4. Repeat the important state transitions on mobile. Check startup and slow loading, empty and dense views, save feedback, offline, errors and retry. Make sure forms and actions appear together. Rotate or resize mid-flow and verify that input and view state are preserved where expected.
5. Repeat the critical data paths using the desktop expectations. Create, edit and move a record, reopen it, verify recurrence or calendar views, and upload or download a supported file where relevant. Exercise mobile-specific interruptions, such as a background and resume cycle during an edit or sync. Check the same records before and after and confirm expected server state when applicable.

If the owner also requests an installed PWA or native app pass, repeat the critical flows there. Record that coverage separately and call out behaviors the browser could not exercise.

## Close the Pass

Capture a screenshot of every in-scope mobile screen in a representative settled state for each distinct supported layout. Include screenshots of applicable mobile-only menus, overlays, loading, empty, error and recovery states when they change what the user sees. Record the route, viewport or device, theme, state, build and result. Capture short clips when still images miss behavior.

Inspect the images together across widths and compare shared patterns with desktop. Check hierarchy, spacing, typography, tap targets, labels, clipping, safe areas and how loading and error states fit the screen. Before and after a visual fix, capture the same scenario and check related screens that use the same component. Share redacted evidence through the project's normal workflow. Use the desktop skill's data-path review for mobile-specific persistence or sync code. After a fix to shared UI or data logic, rerun the affected desktop flow and mobile cases before reporting the result.
