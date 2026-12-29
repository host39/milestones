---
name: review-accessibility
description: Optional check that people with disabilities can use the main flows of an application with a screen. Run it only when the owner says yes, alone or beside a project review. It files GitHub issues and fixes nothing.
---

# Review Accessibility

This check is optional and comes second to everything in the [project review](../review-project/SKILL.md). It runs only when the owner said yes, and it stays small. It follows the rules of that skill for reading old issues, for findings, for ratings, for filing and for stopping. The label is `accessibility`.

The measure is [WCAG 2.2](https://www.w3.org/TR/WCAG22/) at level AA. Every finding names the criterion that it breaks.

## Scope

Take sign-in and the two to five main flows of `docs/IDEA.md`, in the light and the dark theme. Leave out rare settings pages. Run the application with invented data, on the production build when there is one.

## Checklist

| Item | How to check | Fails when | WCAG |
| --- | --- | --- | --- |
| **ACC-01** An automatic check is clean | Run axe on each screen of the flows, with the tags `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa` and `wcag22aa` | It reports a violation that a look at the screen confirms | Several |
| **ACC-02** The keyboard is enough | Do each flow without a mouse | A control cannot be reached or used, the focus is trapped, or the order makes no sense | 2.1.1, 2.1.2, 2.4.3 |
| **ACC-03** The focus can be seen | Watch it during ACC-02 | It is invisible, or a bar or dialog covers it completely | 2.4.7, 2.4.11 |
| **ACC-04** Everything has a name | Read the names, roles and states in the accessibility tree of the browser | A button, field, icon or changed state has no name or a wrong one | 4.1.2, 1.1.1, 3.3.2 |
| **ACC-05** Text and controls stand out | Measure doubtful colors | Text is below 4.5 to 1, large text below 3 to 1, or a control or its state below 3 to 1 | 1.4.3, 1.4.11 |
| **ACC-06** Color is not the only sign | Look at errors, states, charts and links in text | Without color the meaning is gone | 1.4.1 |
| **ACC-07** Large text still works | Zoom to 200 percent, then set the width to 320 pixels | Text or a control is cut off, or reading needs scrolling in two directions | 1.4.4, 1.4.10 |
| **ACC-08** Targets can be hit | Measure small controls, and look for actions that need dragging | A target is below 24 by 24 pixels without enough space around it, or dragging has no other way | 2.5.8, 2.5.7 |
| **ACC-09** Errors and changes are told | Send a wrong form, and wait for a message that appears by itself | The error is not in words next to its field, or a screen reader gets no notice of the message | 3.3.1, 4.1.3 |

What the criterion itself exempts is a pass, such as the contrast of a disabled control or a logo, scrolling in a wide table or a map, and the size of a link inside a sentence. An automatic check finds only a part of the problems, so the other items count as much. For an Android application, use its accessibility settings, TalkBack and large text for ACC-02, ACC-04 and ACC-07, and say what you could not run. Rate a flow that someone cannot finish as High, an obstacle in it as Medium and a single small break as Low.

## Finish

You are done when each item has a result for each flow in scope. Report as the project review does. When all items pass, say that the checked flows need no changes and name the flows. This is a check of the main flows and no proof of full conformance.
