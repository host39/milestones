---
name: build-tickets
description: Build the open GitHub issues of a repository in order, until every unblocked ticket is merged or reported as blocked. Also the home of the rules for choosing, planning and delegating delivery work.
---

# Build Tickets

When reading GitHub issues, pull requests or discussion, [check each author](../read-github/SKILL.md).

Read all the tickets, put them in order, then build, prove and merge them one by one. For a single request without a backlog, use only [Plan a Ticket](#plan-a-ticket), [Agents and Cost](#agents-and-cost) and [Stay on Track](#stay-on-track). A few lines of plan are enough for a small fix.

The owner can start it with this request.

```text
Follow .claude/skills/build-tickets/SKILL.md for <REPOSITORY_URL>. The mode is <human-reviewed or autonomous>.
```

The [working agreement](../../DEVELOPMENT.md) and the target's own instructions apply together with this page.

## Know the Mode

Ask for the mode when the owner did not name it, before the first pull request. Never write it down in the repository or an issue. [Create tickets](../create-tickets/SKILL.md#ask-for-the-mode) says how the mode changes the size of the tickets.

| | Human-reviewed | Autonomous |
| --- | --- | --- |
| Before the merge | Green checks, an AI review and the approval of a person | Green checks and an AI review |
| Who merges | The person, or you after their approval | You |
| While a pull request waits | Go on with tickets that do not need it. Build at most one ticket on top of an unmerged one | Does not apply |

Autonomous mode is the owner's permission to merge your own tickets. It covers no release, tag, version, production change or deleted data.

## Read the Queue

1. Read the owner's scope, `docs/ROADMAP.md`, all open issues on every page and the active pull requests. Read the description, comments, labels, dependencies and linked decisions of a ticket before you commit to it.
2. Compare each ticket with the default branch. Reuse what works. When the outcome is already there, verify it and close the ticket.
3. Leave out tickets marked `human-blocked`, `blocked` or `later`. Never start a `human-blocked` ticket. Only the owner removes that label. For a `blocked` ticket, check whether what lifts it has happened. If it has, write the evidence on the ticket, remove the label and take it into the queue.
4. Work with other people's open pull requests and never around them. Keep their changes.
5. For application delivery, apply the [security follow-up rule](../security-check/SKILL.md#the-hardening-issue) once for each project.
6. If nothing can be built, say why and stop. If tickets are missing for a step of the roadmap, say so and let [create tickets](../create-tickets/SKILL.md) file them.
7. The queue is fixed when the build starts. A ticket that is filed later joins it only when it is Critical or High, when a ticket in the queue cannot be finished without it, or when the owner adds it. All others wait for the next build, so that this one can end.

## Use the Roadmap Issue When Available

Reuse the existing open roadmap issue if there is one. Create a single issue named "Roadmap" only when running Build Tickets as part of initial project setup. For an established project with no open roadmap issue, build from the existing GitHub issues in dependency order. A routine build, a fresh agent session, or a closed roadmap issue does not trigger creation.

When using a roadmap issue, start it with a line that says it tracks the order of work and is not an implementation ticket.

```markdown
> This issue only tracks the order of work. Do not implement it.

## Back End

- [ ] #12
- [ ] #13, after #12

## Web

- [ ] #14

## Waits for the Owner

- #15, approve the macOS app
```

- Order the list by [platform scope](../ship-change/PLATFORMS.md), from the back end to the desktop. Leave out what the project does not have. Inside a part, order by dependency, then by the owner's priority, then by severity, then by the roadmap.
- What the owner names as first goes before the order of the parts. Critical and High findings do too, in a first part named "Fix First". No ticket comes before one that it depends on.
- macOS and Windows join the list after the owner has approved them and their work tickets exist.
- After verifying the result on the default branch, tick the ticket and add the pull request to its line if a roadmap issue is in use. Otherwise, track the result on the work issue and its pull request.
- When a roadmap issue is in use, keep the ordered list there. Otherwise, use the existing GitHub issue queue without creating a separate tracker. A [checkpoint](CHECKPOINT.md) holds only the steps inside one ticket and stands on that ticket.

## Plan a Ticket

1. Read the task with its comments, the current code and any checkpoint that exists. State the outcome and what is not part of it. Name what works, what is missing and which parts and interfaces other people own. Use [bootstrap](../bootstrap-project/SKILL.md) when you start a project or take one over.
2. Follow the ticket's steps and "Done When". For work of several steps, record the order, the affected paths, the proof and the blockers in the [checkpoint](CHECKPOINT.md), unless the project has its own format.
3. Know the finish line. A first version needs one real flow that works, with its failures. Broken main flows, lost data and access without permission are fixed before shipping. Polish waits for the owner's feedback.
4. Respect a request that is only about planning, review or documentation.

## Build a Ticket

1. Keep one ticket active. Take one branch and one pull request for each ticket. Small fixes with the same cause may share one, with one commit for each issue.
2. Write the code by the [code quality rules](../code-quality/SKILL.md) from the first line, with the rules of its language and the [performance checks](../code-quality/PERFORMANCE.md) that fit the change. The review uses the same rules, so what you skip comes back as an issue.
3. When the ticket fixes a broken rule, fix the rule and not only the case in the ticket. List every path that has to keep it, check it in one place that they all pass through, and add a test that fails for a path without the check. When one place is not possible, check each path and test each. Put the list of paths into the pull request.
4. Build and test the behavior first. Add the documents that the change needs to the same pull request.
5. Let the formatters and linters fix what they can. Then run the [local checks](../run-checks/SKILL.md).
6. Open the pull request by [ship a change](../ship-change/SKILL.md), with `Closes #<number>` when it fulfills the whole ticket. When a part stays open, write down what is left and keep the ticket open.
7. Get the pull request [reviewed](../review-project/SKILL.md) by an agent that did not write it, and fix the findings. The second and the third round look only at the open findings and the lines that changed since. When a finding of Medium or above is still open after the third round, do not merge. Label the ticket `human-blocked`, say what is open and go on with the next one. After the owner has decided, or a person asked for changes, the rounds start again at one and look only at that.
8. Merge it when the [mode](#know-the-mode) allows it. Verify the result on the default branch and update the roadmap issue if one is in use. When it does not hold there, open the ticket again and fix that first.
9. Before the next ticket, read its new comments, labels and pull requests and compare it with the merged code.

When a ticket turns out to be wrong or too big, say so in a comment. Split it when the parts are clear. Ask the owner when the outcome itself is in question. Work that you discover on the way becomes a new ticket in the [ticket format](../create-tickets/TICKET.md), unless the current one cannot be finished without it. Check first that no issue or pull request covers it.

## Agents and Cost

[Models and tokens](../../shared/MODELS.md) says which model fits, how many workers run at once and what their brief holds. Use the target's own agent workflow when it has one.

- The lead owns design, integration, acceptance and shipping. There is one integration owner, one build slot and one publisher.
- Use one named worker for each substantial stream of work, and keep it for the tests and corrections. Do small tasks and waiting for CI yourself. A worker does not delegate further.
- Get an independent review for design changes that are hard to undo and for security changes with serious consequences. Without helpers, review the combined diff in a separate pass.

## Stay on Track

- Keep to the owner's budget and working times. Base estimates on comparable work, say how sure you are and report measured use only when you have it. Explain a percentage by naming what is done and what is left.
- Read the smallest diff or failure that answers the question. Keep raw logs private.
- After two attempts with the same symptom, make a smaller case, look into the dependency or change the approach. When that fails too, label the ticket `blocked` with the evidence and what would lift it, or tell the owner when there is no ticket, and go on with work that does not need it.
- Look at the plan again when the scope grows, progress stops or estimates slip. Stop when the acceptance is met.
- When you pause or hand over, save the last verified state and the next action. Check an interrupted command before you repeat it. Resume only when you may.

## Finish

You are done when every ticket of the queue without a block is merged and every other one is reported with what holds it back. In human-reviewed mode, stop as well when only pull requests that wait for a person are left, with the tickets that need them. List those in the order in which to read them, and go on when the owner has answered.

Report what shipped, each block with its reason, the models and agents that really worked, the tickets that wait for the owner and the ones that wait for the next build. Leave out deferred policies unless they affected the work. Do not look for more work. A [review](../review-project/SKILL.md) comes next, when the owner asks.
