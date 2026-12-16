# Product Requirements

## The Product

Milestones is personal planning for someone balancing several projects. It should answer what the person is working toward, what is active and what will fit into the same week. It replaces the need to use a team tracker for personal work, without recreating team administration or making Taskies carry the whole long-term plan.

## Organize Work at the Right Level

- **Goal:** A durable aim such as Health. The user can see all goals together, with counts of open, active and completed projects. A goal does not need dates or an artificial completion percentage.
- **Project:** An outcome under a goal, with tasks that determine whether it is done. When all work is complete, finish the project; adding new work makes it active again. The user can move projects between states such as Icebox and In Progress and compare projects from one goal or several.
- **Task:** A unit of planned work with dates when known and optional time tracking. An unscheduled task is still valid. View tasks as a list, a board or a Gantt chart, including tasks across several projects at once so personal capacity and conflicts are visible.
- **Subtask:** A step under a task that the user can show or hide while scanning the plan. Keep this the last level so a small item does not acquire a deep hierarchy of its own.

### Additional Project Details

- **Goal:** top-level list of ongoing aims, no start/end dates or progress bar. Show counts of open, in-progress and completed projects. An enduring aim like Health can contain Mental Health and Physical Health projects; recurring actions belong at the task level.
- **Project:** child of a goal; complete when all tasks are done and reopen when a new task is added. Project Kanban can show one goal or a configurable set of goals; support statuses such as In Progress and Icebox.
- **Task:** belongs to a project; optional start/end fields until known, then use them for planning. Support time tracking and list, Kanban and Gantt views for tasks in one or multiple projects, so the user can spot overlapping work.
- **Subtask:** an indented step under a task, expandable/collapsible. No children below this level, for performance and simplicity.

## Move Between Planning and Doing

- Connect a whole project to Taskies if the user wants its full list, or send only the selected task or subtask to a Taskies project they choose. Changes to completion should not require double entry. Using either app on its own remains a supported workflow.
- For recurring work, support the intended Health → Physical Health → Exercise flow: a gym visit is marked in the daily list, the next date advances, and the plan can show the recent activity and accumulated completions. If Habits is linked, Milestones shows the count and can open the habit for detailed dates and frequencies. Decide who owns detailed recurrence history so the integrations do not create competing records.

### Additional Project Details

- Link a whole project to surface its list in Taskies, or send a single task/subtask to the selected Taskies project. Time-track linked work and synchronize status in both directions. Both apps remain usable independently.
- Example: Health → Physical Health → Exercise appears under Periodic Tasks in Taskies. Configure recurrence, complete a gym visit, roll over to the next date, update last completion and increment the Milestones count. Completion dates/history were proposed; confirm ownership and retention rather than storing duplicate event data by default.
- Optionally link a task/subtask to Habits. Show the total completions and deep-link to Habits for dates, frequency and detailed history; the primary habit scheduling integration is with Taskies.

## What to Validate

Plan tasks from several active projects in one view, including an item without dates. Complete all tasks in one project and reopen it by adding another. Send a single subtask to Taskies and verify changes return to the right parent context without moving the entire project.
