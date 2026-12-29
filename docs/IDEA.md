# Milestones: The Idea

## The Idea

Build a fast, self-hosted personal planning tool with the best parts of GitHub Projects and more depth than Kanboard. Focus on one person's capacity across several projects, not team administration. It should answer what the person is working toward, what is active and what will fit into the same week. Separate enduring goals from projects that can finish, and long-term planning from Taskies' daily execution. Build from scratch and make integrations optional.

[Product requirements](./product/requirements.md) hold the detail, and [coverage](./product/coverage.md) maps them to work.

## Who Uses It

| Role | May |
| --- | --- |
| Owner | Plan their own goals and projects, share them and assign tasks |
| Editor, viewer | Change or only see what was shared with them ([roles](./openapi.md#sharing)) |
| Operator and administrator | Host the server and manage accounts |

## What It Does

1. A person must be able to create enduring goals and see each goal's open, active and completed projects.
2. A person must be able to create projects under goals, move them between states such as Icebox and In Progress, and compare projects from one or several goals.
3. A person must be able to plan tasks, with dates when known and optional time tracking.
4. A person must be able to add one level of subtasks and show or hide them.
5. A person must be able to view tasks as a list, board or Gantt chart, across several projects at once, to see capacity and conflicts.
6. A person must be able to share a goal or project and assign its tasks, and nothing about sharing shows until someone is invited.
7. A person must be able to send a whole project, or one task or subtask, to a Taskies project they choose, without entering completion twice.
8. For recurring work, the plan must be able to show the next date, recent activity and the accumulated count.
9. A person who links Habits must see the completion count and be able to open the habit for its history.

## Rules

- A goal has no dates or completion percentage.
- A project is complete when all its tasks are done and becomes active again when work is added.
- A task without dates is valid. Subtasks have no children, for performance and simplicity.
- Sending one item to Taskies never moves the entire project, and changes return to the right parent.
- Milestones and Taskies each work on their own.
- Detailed recurrence history must not be duplicated between apps by default.

[Data model](./product/data-model.md) holds the field rules and limits built so far.

## Platforms and Constraints

- Web, then Android and Linux desktop. macOS and Windows follow [platform scope](../.claude/skills/ship-change/PLATFORMS.md).
- Self-hosted, with a Rust API and one shared interface for the browser and Tauri apps.
- Accounts can use [end-to-end encryption](./encryption.md).

## Not Doing

- Team administration.
- Subtasks below the first level.
- iPhone and iPad apps.

## Later

- Further team features ([coverage](./product/coverage.md)).

## Assumptions

- "Fast" is judged by the person using it, since no source sets a number.

## Open Questions

- Which app owns detailed recurrence history, and how long is it kept, for linked and unlinked work?
- Which interface languages should Milestones support?

## Words

| Term | Meaning |
| --- | --- |
| Goal | A durable aim, such as Health |
| Project | A finishable outcome under a goal, or under No Goal |
| Task, subtask | A unit of planned work and a step under it |
| Capacity | How much one person can fit into the same period |

## What to Validate

1. Plan tasks from several active projects in one view, including one without dates.
2. Complete every task in a project, then reopen it by adding another.
3. Send one subtask to Taskies and see its changes return to the right parent without moving the project.
