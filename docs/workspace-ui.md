# Workspace UI

The browser, desktop, and Android builds render the same React workspace. Tauri 2 loads the locally bundled Rsbuild output. Hash routes identify goals, project views, tasks, and combinations of selected goals and projects. A link resolves against the workspace available on that device.

## Design System

The [UI guide in issue #7](https://github.com/host39/milestones/issues/7) and the [brand kit](./brand/README.md) define the workspace. The web stylesheet imports the brand tokens directly and applies the same styles inside Tauri.

| Element | Treatment |
| --- | --- |
| Canvas and surfaces | Cloud canvas, white surfaces in light mode, Slate text |
| Colour | Burnt Tangerine actions and focus, Tangerine marks for completed work, labelled risk and status |
| Type | Locally bundled Outfit for headings and Inter for text, 14 px body and 13 px table |
| Density | Compact by default, with Comfortable row spacing in Settings |
| Controls | 32 px desktop controls, 44 px primary touch targets, 8 px control radii |
| Themes | System by default, with Light, Dark, and High Contrast in Settings |
| Mobile | Goal picker, one board column per swipe, task cards, detail and date sheets |
| Keyboard | Ctrl or Cmd K for search, Ctrl or Cmd J for its Ask AI tab, Shift ? for shortcuts |

## Hierarchy and Completion

Goals show separate counts of open, in-progress, and completed projects. A project completes automatically when it has tasks and all of them are done. Adding work or reopening a task resumes a completed project in In Progress. An empty project is open by default. The project board supports manual moves between Icebox and In Progress, and the task board controls task status.

A task can have one level of subtasks. Subtask checkboxes update their own progress. The parent task has its own status, optional dates, and optional tracked minutes.

## Verification

Run `make check` for the repository gate. Build the web app and run the Playwright suite to exercise the production bundle.

```bash
pnpm --filter @milestones/web build
pnpm --filter @milestones/web exec playwright install chromium
pnpm --filter @milestones/web exec playwright test
```

The suite exercises creation, view switching, inline edits, undo, keyboard search, multi-project selection, date editing, and the mobile picker and sheet. It runs axe on the main screens.

## Roadmap

- [x] Import and verify the Rust and Tauri 2 scaffold.
- [x] Build the workspace screens and local editing flows from issue #7.
- [ ] Connect the workspace to the API and implement shared persistence, auth, and sync.
- [ ] Connect Ask AI to a configured provider with an explicit approval step for edits.
- [ ] Move image attachments to the upload service and wire the remaining server-backed workflows.

The initial frontend persists its sample workspace in browser or WebView storage. Attachments are limited to small local images. The web policy and Tauri CSP keep the interface, icons, and fonts local. Ask AI exposes its search tab and panel with a disconnected state pending provider work.

## How to Resume

Use `make dev-web` or `make dev-desktop` to open the sample workspace. Start the API work from the roadmap in [issue #2](https://github.com/host39/milestones/issues/2) and keep the workspace screens aligned with the UI guide when wiring real data.
