# Workspace UI

The browser, desktop, and Android builds share one React codebase. Tauri 2 loads the locally bundled Rsbuild output. Hash routes identify goals, project views, tasks, and combinations of selected goals and projects. A link resolves against the workspace available on that device.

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

The suite exercises creation, view switching, inline edits, undo, keyboard search, multi-project selection, date editing, the mobile picker and sheet, and the signed-in screens against mocked API answers. It runs axe on the main screens.

## Three Data Sources

| Screens | Data | Code |
| --- | --- | --- |
| Signed in, in the browser or as an installed app | The API, through the web session | `apps/web/src/planning/` |
| Signed in, in the Android app | The API, through the app's own session and native commands | `apps/web/src/android/` |
| Sample workspace, in `make dev-web` and the desktop build | Browser or WebView storage | `apps/web/src/workspace/` |

All use the same sidebar, goal picker, Home sections, cards, board and dialogs from `apps/web/src/workspace/`. The web policy and Tauri CSP keep the interface, icons and fonts local.

To see the signed-in screens during development, start the API with `WEB_ORIGIN` and `AUTH_PUBLIC_URL` set to `https://localhost:4000` and run `make dev-web-https`.

## Signed-In Screens

| Screen | What It Holds |
| --- | --- |
| Sidebar | Search, Home, Inbox and the tree of goals and projects. Ticking goals or projects shows them together |
| Home | Goals, Tasks Due and Projects. Each section keeps its own range, and Customize Home changes the order. Assigned to Me narrows Tasks Due in a shared workspace |
| Inbox | Invitations, assignments, mentions and comments, each read or unread, and which kinds to hear about. Shows once there is something to tell |
| Goal | Project counts and its projects as a board, table or roadmap. Edit Goal changes or deletes it |
| Project | Progress, dates and health, then its saved views. The Display menu holds grouping, slicing, summary, columns, Edit View and Project Fields |
| Selection | The projects of the ticked goals, or the tasks of everything ticked. Shared tasks can be narrowed to one person, and People shows what each person works on |
| Task panel | Fields, description and estimate, then assignees, comments, custom fields, dependencies, subtasks, labels, files and activity |
| Search | Goals, projects and tasks. Its Ask AI tab continues in the right panel, and shows only when a provider is set up |
| Settings | Appearance, account, backups and [Connected AI Apps](./mcp.md) |

A shared goal or project links to its People layout as Workload. Planned Work spreads each estimate evenly over the days a task has left and over the people on it. Overdue work counts for this week, and the estimate of a task stands for its subtasks too. Nothing about people shows until someone joined. Then typing `@` in a comment or description suggests people, and a mention in a comment links to that person's work. Mute a project in its People dialog.

Updates on a goal or project holds its status updates. The state of the newest one replaces the health computed from the dates in the header, cards and tables.

The browser stores the Home choices and the appearance on the device.

## Android Screens

The Android app has the same routes as the browser. On a phone, the sidebar becomes a bottom bar with Home, Goals and Search, and New floats above it.

| Screen | What It Holds |
| --- | --- |
| Home | Goals, Tasks Due and Projects, with the same Customize Home choices |
| Goals and Projects | A sheet with progress for each project. Ticking goals or projects shows them together |
| Project | Its tasks grouped by status, then its saved Tables, Boards and Roadmaps. A note counts the views that open only on the web |
| Task sheet | Title, status, priority and description, with Mark Done and Save |
| Search | Titles of goals, projects and tasks, and the Ask AI tab when a provider is set up |
| Settings | Appearance, account, server and backups |
| Unlock Your Data | Shown in place of an [encrypted account](./encryption.md) until the phone has its key |

Manage saved views, connected AI apps, dates in a task, subtasks, labels, files and comments in the browser. Roadmap dates can be changed in both.
