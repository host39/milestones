# Milestones UI Guide

This is the UI guide for every Milestones client (web, PWA and Android). The screens in `screens/` are the target design, and the rules below say how to build them. UI work follows this guide; a change to the look or the layout updates this guide and the screens first.

Colours and fonts come from the brand kit: use the tokens in [`docs/brand/colors/tokens.css`](../brand/colors/tokens.css), never raw hex values in components.

## Screens

### Desktop (1440 x 960)

| Screen | File |
| --- | --- |
| Home | [`screens/main.png`](screens/main.png) |
| Goal board | [`screens/goal.png`](screens/goal.png) |
| Project table and side panel | [`screens/table.png`](screens/table.png) |
| Project board | [`screens/board.png`](screens/board.png) |
| Roadmap and AI assistant | [`screens/roadmap.png`](screens/roadmap.png) |
| Several projects at once | [`screens/multi.png`](screens/multi.png) |
| Search | [`screens/search.png`](screens/search.png) |
| Search, Ask AI tab | [`screens/search-ai.png`](screens/search-ai.png) |
| Keyboard shortcuts (Shift ?) | [`screens/help.png`](screens/help.png) |

### Mobile (390 x 844, Android and PWA)

| Screen | File |
| --- | --- |
| Home | [`screens/mhome.png`](screens/mhome.png) |
| Project list | [`screens/mproject.png`](screens/mproject.png) |
| Board, one column | [`screens/mboard.png`](screens/mboard.png) |
| Roadmap and date sheet | [`screens/mroadmap.png`](screens/mroadmap.png) |
| Task sheet | [`screens/mtask.png`](screens/mtask.png) |
| Goal and project picker | [`screens/mpicker.png`](screens/mpicker.png) |
| Search | [`screens/msearch.png`](screens/msearch.png) |

`source/` holds the HTML of each screen and `canvas.json` (board sizes and design notes). Read exact sizes, spacing and copy there when a screenshot is not enough.

## Direction

- A calm, dense planning tool. Cloud canvas (`--ms-canvas`), white surfaces (`--ms-surface`), Slate text (`--ms-fg`, `--ms-muted`) and one orange accent (`--ms-accent`) for actions.
- Tangerine (`--ms-done`) appears only where work is finished: done bars, reached milestones, completed counts. It is never text.
- Red (`--ms-at-risk`) marks late, overdue, blocked and at-risk work only.
- One shape across both sizes: the goal and project tree on desktop becomes a full-screen picker on mobile; the item side panel becomes a bottom sheet; board columns become one swipeable column; the table becomes cards.
- Goals never show dates or a progress bar, only open, in-progress and completed project counts. Projects and parent tasks get progress bars.

## Layout

- Desktop: a 280 px sidebar on the left, the main area in the middle (up to 1240 px wide), and the right side free for task details and the Ask AI panel.
- The sidebar holds only Search, Home, the goal and project tree, Help, Settings and the account. There is no My Work entry: every task is yours.
- The sidebar is a tree. Every goal stays visible, and the goal you are in opens to show its projects. Tick boxes combine several goals or projects.
- Ticking goals shows their projects in the main area. Ticking projects, even from different goals, drops the main area to their tasks, grouped by project. A goal with some projects ticked shows a dash.
- A project page has a header (breadcrumb, title, progress bar, dates, status, Taskies link state, New Task), view tabs (Plan, Board, Roadmap, New View), then the filter bar with Display and Save View.
- Clicking an item opens it in the side panel with Open Full Page; on mobile it opens as a bottom sheet with the main action (Mark Done) pinned at the bottom.
- Home sections pick their own range (This Week, This Month and so on) and can be rearranged with Customize Home.

## Search, Filters and AI

- Ask AI has no buttons of its own. It is a tab inside search (Ctrl K, then Ctrl J; on mobile Search, then Ask AI), and its answers continue in the right-hand panel, which can read and change anything with the person's approval.
- Filters are chips (field, operator, value, remove) that can be clicked, typed into, or written by AI with the AI button at the right end of every filter bar.
- Help text stays off the screens. Shift ? opens Keyboard Shortcuts, which will link to help docs later.

## Type

| Use | Font | Size and weight |
| --- | --- | --- |
| Body | Inter (`--ms-font-body`) | 14 px, 400, line height 1.45 |
| Small, labels, pills | Inter | 12 to 13 px, 400 or 500 |
| Page title | Outfit (`--ms-font-heading`) | 28 px, 600, letter spacing -0.01em |
| Section title | Outfit | 17 to 18 px, 600 |
| Big counts | Outfit | 22 px, 600 |

## Components

| Component | Spec |
| --- | --- |
| Button | 32 px high, 12 px side padding, 8 px radius, 1 px `--ms-line` border, surface fill, 13 px 500 |
| Primary button | Accent fill and border, `--ms-on-accent` text |
| Card | Surface fill, 1 px `--ms-line` border, 12 px radius, 16 px padding |
| Status pill | 22 px high, fully rounded, dot plus label, 12 px 500 |
| Label | 20 px high, 6 px radius, 1 px `--ms-line` border, 12 px |
| Filter chip | 24 px high, 6 px radius, canvas-tint fill |
| Progress bar | 6 px high, fully rounded, `--ms-progress` on `--ms-progress-track`, Tangerine for the done part where shown |
| Sidebar row | 32 to 34 px high, 8 px radius; the current page has a surface fill and border |
| Icons | 16 px line icons, 1.8 stroke, round caps and joins, `currentColor` |
| Goal colour | Each goal has its own colour (for example teal, indigo, fuchsia, amber) for its tile and tick box; never used for status |

## Keyboard Shortcuts

| Area | Action | Keys |
| --- | --- | --- |
| General | Search | Ctrl K |
| General | Ask AI | Ctrl J |
| General | Keyboard shortcuts | Shift ? |
| General | New task | N |
| General | Go home | G H |
| Views | Plan, Board, Roadmap | 1, 2, 3 |
| Views | Edit filters | F |
| Views | Ask AI to write a filter | Shift F |
| Views | Save view | Ctrl S |
| Tasks | Open task | Enter |
| Tasks | Mark done | X |
| Tasks | Close panel | Esc |
| Tasks | Select several | Shift Click |
| Board and Roadmap | Move card | Shift Left or Right |
| Board and Roadmap | Next or previous card | Up, Down |
| Board and Roadmap | Zoom in or out | +, - |
| Board and Roadmap | Jump to today | T |

## Accessibility

- Text tokens meet WCAG AA (4.5:1) on canvas and surface; keep to them.
- Colour is never the only signal: status pills carry a label, overdue dates say "Overdue", goal tick boxes carry the goal name.
- Every icon-only button has an `aria-label`; tick boxes in the tree are `role="checkbox"` with `aria-checked` (and `mixed` for the dash).

## Open Points

These were assumptions in the design, not decisions:

1. Sample goals, projects and tasks are invented.
2. Filter syntax uses `project:` as well as `goal:`, since #9 still has examples from the old hierarchy.
3. Project states use Icebox, In Progress and Done (#4, #11); counts say open, in progress, completed.
4. Offline is drawn as read-only with a banner (decision open in #8).
5. Custom field types shown are only the five decided ones (#10).
6. Sharing, comments and insights (#19, #20) are later, so they are left out.
7. The Android app is drawn as a native-feeling layout; native or wrapped is still open (#15).
8. Dark and high-contrast themes are not drawn; the brand tokens already define dark values.
