# Milestones UI Guide

This folder holds the approved UI design for Milestones: screenshots of every screen, the screens as standalone HTML, and the rules below. The web app and the Android app follow this guide. When a screen is built, it matches its design here; when the UI needs to differ, change this guide first in the same pull request.

The brand (logo, colour tokens, fonts) lives in [`docs/brand`](../brand/README.md). This guide says how the app uses it.

## Files

| Path | Holds |
| --- | --- |
| `screens/*.png` | Screenshots at 2x (desktop 1440 x 960, mobile 390 x 844) |
| `source/*.html` | The same screens as standalone HTML, for exact sizes, colours and markup; open one in a browser |

## Direction

A calm, dense planning tool. A light Cloud canvas, white surfaces, Slate text and one orange accent for actions. Tangerine appears only where work is finished: done bars, reached milestones, completed counts.

One shape across both sizes:

- The goal and project tree on desktop becomes a full-screen picker on mobile.
- The item side panel becomes a bottom sheet.
- Board columns become one swipeable column.
- The table becomes cards.

Goals never show dates or a progress bar, only open, in-progress and completed project counts. Projects and parent tasks get progress bars.

## Sidebar

The sidebar is a tree: every goal stays visible, and the goal you are in opens to show its projects. Tick boxes combine several goals or projects.

- Ticking goals shows their projects in the main area.
- Ticking projects, even from different goals, drops the main area to their tasks, grouped by project.
- A goal with some of its projects ticked shows a dash.

The sidebar holds only Search, Home, the tree, Help and Settings. The right side stays free for task details and the Ask AI panel.

## Search, Ask AI and Filters

- There is no My Work view, in the sidebar or the mobile bar: every task is yours.
- Ask AI has no buttons of its own. It is a tab inside search (`Ctrl K`, then `Ctrl J`; on mobile, Search then Ask AI). Its answers continue in the right-hand panel, which can read and change anything with your approval.
- Filters are chips you can click, type into, or have AI write with the AI button at the right end of every filter bar.
- Home sections pick their own range (This Week, This Month and so on) and can be rearranged with Customize Home.
- No help text on the screens. `Shift ?` opens Keyboard Shortcuts, which later links to the help docs.

## Tokens

Use the variables in [`docs/brand/colors/tokens.css`](../brand/colors/tokens.css); the hex values below are the light theme the screens use.

| Role | Value |
| --- | --- |
| Page background | Cloud `#F8FAFC` |
| Surface | `#FFFFFF` |
| Text | `#1E293B`; secondary `#334155`; muted `#64748B` |
| Borders | `#E2E8F0`; row dividers `#F1F5F9`; empty bar track `#E2E8F0` |
| Accent (buttons, links, focus) | `#C2410C`; hover and pressed `#9A3412`; tint `#FFF7ED`, `#FFEDD5` |
| Finished work | Tangerine `#F97316` (bars and marks only, never text) |
| Danger, overdue, at risk | `#B91C1C` on `#FEF2F2` |
| Headings | Outfit 600 |
| Body | Inter 400 and 500, 14 px, line height 1.45; tables 13 px; meta 12 px |
| Radii | Controls 8 px; labels 6 px; pills and bars 999 px; sheets and cards 12 to 16 px |
| Control height | Buttons 32 px on desktop; touch targets at least 44 px on mobile |

Project colours (`#4338CA`, `#0F766E`, `#A21CAF`, `#B45309` and so on) mark a project only; they never carry meaning on their own.

## Screens

### Desktop

| Screen | Shows |
| --- | --- |
| ![Home](screens/desktop-home.png) | Home: sections with their own ranges |
| ![Goal board](screens/desktop-goal.png) | A goal: its projects with open, in-progress and completed counts |
| ![Table](screens/desktop-table.png) | Project table grouped by status, with the task side panel |
| ![Board](screens/desktop-board.png) | Project board |
| ![Roadmap](screens/desktop-roadmap.png) | Roadmap with the Ask AI panel |
| ![Several projects](screens/desktop-several-projects.png) | Several projects ticked at once, tasks grouped by project |
| ![Search](screens/desktop-search.png) | Search (`Ctrl K`) |
| ![Ask AI](screens/desktop-search-ai.png) | Search, Ask AI tab (`Ctrl J`) |
| ![Shortcuts](screens/desktop-shortcuts.png) | Keyboard shortcuts (`Shift ?`) |

### Mobile (Android and PWA)

| Screen | Shows |
| --- | --- |
| ![Home](screens/mobile-home.png) | Home |
| ![Project list](screens/mobile-project-list.png) | Project tasks as cards |
| ![Board](screens/mobile-board.png) | Board, one column at a time |
| ![Roadmap](screens/mobile-roadmap.png) | Roadmap with the date sheet |
| ![Task](screens/mobile-task.png) | Task bottom sheet |
| ![Picker](screens/mobile-picker.png) | Goal and project picker |
| ![Search](screens/mobile-search.png) | Search |

## Open Points

The design took these as given where the issues were unclear. Each is open until its issue decides it.

1. Sample goals, projects and tasks are invented.
2. The filter syntax uses `project:` as well as `goal:` (#9).
3. Project states are Icebox, In Progress and Done (#4, #11); counts say open, in progress, completed.
4. Offline is drawn as read-only with a banner (#8).
5. Only the five decided custom field types are drawn (#10).
6. Sharing, comments and insights (#19, #20) are later and left out.
7. Android is drawn as a native-feeling layout; native or wrapped is still open (#15).
8. Dark and high contrast themes are not drawn; the brand tokens already define dark values.
