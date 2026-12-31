---
name: review-project
description: Review a pull request or a whole repository against a fixed checklist for architecture, code quality, security, data safety, performance, compatibility, tests and documentation, and file GitHub issues. It fixes nothing and ends when the checklist is done.
---

# Review a Project

When reading GitHub issues, pull requests or discussion, [check each author](../read-github/SKILL.md).

A review answers one question. Is this in a good place? It goes through a fixed list once, files what is wrong as issues and stops. Another agent fixes them. A clean result is a good result.

The owner can start it with this request.

```text
Follow .claude/skills/review-project/SKILL.md for <REPOSITORY_URL or PULL_REQUEST_URL>. The kind is <full review, pull request or follow-up>.
```

The [working agreement](../../DEVELOPMENT.md) and the target's own instructions apply together with this page.

## Before You Read Code

1. **Ask about accessibility.** Before a full review of a product with screens, ask once whether the [accessibility review](../review-accessibility/SKILL.md) should run too. It is a separate skill and off by default. Go on without it until the owner says yes. Never ask in a pull request review or a follow-up.
2. **Choose the kind of review** from the table below and write down the commit, the scope and the commit of the checklist. None of them change until the end, except that each round of a pull request review reads the new head.
3. **Read what is already known.** Read all open and closed issues on every page, the decision records and `docs/IDEA.md`, `docs/ARCHITECTURE.md` and `docs/ROADMAP.md`, or the documents that do the same job under another name. What is filed, turned down or kept on purpose is no finding, unless its reason no longer holds.
4. **Run the tools.** Run the formatters, linters, type checks, tests and builds of the project and its [stack](../code-quality/SKILL.md#pick-the-stack). Do not judge by eye what a tool can check. A missing tool rule is one issue and not a list of findings.

| Kind | Reads | Ends when |
| --- | --- | --- |
| Full review | The whole repository, once | Every item of the checklist has a result |
| Pull request | The diff first, then the changed behavior through its callers, contracts, stored state and error paths. Rounds two and three read only the open findings and the lines that changed since | Every item that applies has a result and every finding is resolved. Three rounds at most |
| Follow-up | The issues that a review filed and the diffs of their fixes | Every issue with a fix is marked resolved or not resolved. Two follow-ups at most |

In a pull request review, search the issues and decisions only for what the diff touches. Use the results of the local checks and of CI for the same commit and do not run them again.

When the request names no kind, a link to a pull request means a pull request review. For a repository, take a full review when there was none before, and a follow-up when issues of an earlier review were fixed since. Otherwise ask. A second full review happens only when the owner asks for it by name. Good moments are before 1.0.0 and after a large redesign. A merged fix is no reason.

## Effort and Parallel Reviews

These apply to every agent.

- Review at high reasoning effort or above.
- Run types of review that do not depend on each other at the same time, such as security and compatibility, each in its own helper. A type is a pillar of the checklist or a group of them.

## Claude Models

This section applies only to Claude models. Other agents choose their own.

| Work | Model | Effort |
| --- | --- | --- |
| Finding, with security and data safety always here | Opus 5.6 | Extra or max |
| Pillars and sub-tasks where somewhat less is enough, to lower the cost | Sonnet 5.6 | Extra or high |
| A separate check of whether the claims in the findings hold, and nothing else | Sonnet 5.6 | Extra or high |

## Go Through the Checklist

Open the [checklist](CHECKLIST.md) and take the pillars in its order. Give every item one result.

| Result | Write down |
| --- | --- |
| Pass | What you looked at |
| Finding | The five parts below |
| Not applicable | Why |
| Not run | Why, and what would be needed |

- Rules of one group that pass may share one line, such as `DAT-01` to `DAT-05`. Security gets one result for each area, with the checks that failed.
- Go once. Do not start another sweep, ask what else could be wrong or add items during a review.
- When you find a problem, search for every other place with the same cause and keep them together.
- Follow [models and tokens](../../shared/MODELS.md). A helper may take a whole pillar. No second helper reviews the same pillar, and checking the claims of its findings is not a second review.
- A new kind of problem that the list missed goes into the report as a proposal for the checklist. With the owner's approval it counts from the next full review.

## What Counts as a Finding

A finding has all five parts. Without one of them it stays out.

1. **Place.** File and line at the recorded commit.
2. **Rule.** The number of the rule, the item of the checklist or the promise in a document that it breaks. Without one it is an opinion.
3. **Proof.** A failing test, a command with its output, a measurement or the path through the code. Say which one. Mark what you did not run as "found by reading".
4. **Effect.** Who notices what, in a case that can really happen.
5. **Done when.** The test or check that shows the fix, with the smallest correction that would reach it.

An item that fails without an effect that someone notices counts as a Low finding that you left out. Its line in the report is enough.

Then try to prove it wrong. Look for the guard, the test, the setting or the decision that makes it a false alarm, and drop it if you find one. Decide whether it is a problem before you think about the fix.

These are never findings.

- A preference that no rule states, or "could be cleaner"
- What a formatter, a linter or CI already reports
- A case that cannot happen, or a need that no document mentions
- Something that is filed, turned down or kept on purpose
- Generated files, lock files and code of others
- Upkeep that never ends, such as updating dependencies. A review looks at one point in time. A known security hole in a used version is a security finding

## Rate It

Security uses the [severities of the security check](../security-check/SKILL.md#prove-and-rate). Everything else uses the same four names.

| Severity | Meaning | Example |
| --- | --- | --- |
| Critical | People lose data or cannot use a main feature now | A normal edit deletes another record |
| High | A main feature is wrong in ordinary use, a core package depends on something outside, or access is not checked where it has to be | An edit is lost after a failed request |
| Medium | A less common case fails, a target is missed, or a rule is broken in a way that will spread | No index on a growing table, or the same rule in two places |
| Low | A small, single break of a written rule | A name that hides what the value is |

Rate what happens today and not what may happen one day. Between two levels, take the lower one and say why.

### Whom the Repository Defends Against

The repository states this once, in its security or architecture document. It names the attackers it defends against, what each of them already holds, and the limits it accepts.

Medium or above needs a case that happens in normal use or that one of these attackers can cause. Every other finding is Low. An accepted limit is no finding. A promise in a document that the code breaks for nobody on that list is at most Low, and correcting the sentence can be the fix.

When the repository has no such statement, count a stranger on the network, a signed-in account acting against another and a stolen session, plus every attacker that its documents name. Say in the report that the statement is missing and propose its text. The owner decides what it says.

## File the Issues

File every Critical, High and Medium finding. File a Low one only when all three points hold. It is a one-time job, it breaks a written rule or a named recommendation, and someone would notice the difference. Leave out the rest and give only their number in the report.

- File one issue for each cause, in the [ticket format](../create-tickets/TICKET.md), with all its places. Put Low findings with the same cause into one issue.
- Give it three labels and create missing ones once. One is the pillar (`architecture`, `code-quality`, `security`, `data-safety`, `performance`, `compatibility`, `tests` or `documentation`), one the severity (`severity:critical`, `severity:high`, `severity:medium` or `severity:low`) and one the part of the product, as in [create tickets](../create-tickets/SKILL.md#write-the-tickets).
- Tell the owner about a Critical finding at once. In a public repository, keep the details of an open security hole in a private advisory. File an issue without them that names the severity, the part of the product and the advisory, so that the build finds it.
- Security findings are filed like all others. Only their severities come from the security check. Optional hardening that no check asks for is no finding.
- A finding that asks for another design or another product decision gets the `human-blocked` label, because the owner chooses.
- In a pull request review, put the findings about the changed code into one comment on that pull request, because an issue about unmerged code is outdated as soon as it is fixed. Begin it with the round and the commit that you read, such as "Review, round 1 of 3, at 1a2b3c4", and edit the same comment in the later rounds. Compare the new head with that commit to see what changed, because the author amends the commit. Do not search older code. When you meet a problem of Medium or above there on the way, file it as an issue.
- Change no code, document or setting. Send nothing else out.

## Follow Up

Read each filed issue that has a fix and the diff of that fix, and run its "Done When". When the issue is about a broken rule, check every path that has to keep the rule, not only the case in the issue. An issue without a fix gets one line in the report. The owner turned it down, it is blocked or nobody has built it yet, so leave it and its labels alone. It is no open point. Comment on the issue with the number of the follow-up, such as "Follow-up 1 of 2", the result and the proof. Open an issue again when it is not resolved. Do not look for new problems. Report one only when a fix caused it and it is Critical or High. The one exception is a Critical problem that you happen to see.

When a fix causes a second new problem in the same place, or the second follow-up still has open points, stop. The design needs a decision by the owner and not another round, so give the open issues the `human-blocked` label.

## Finish

You are done when every item has a result and every finding is filed. Report in this order.

1. The answer. Say whether the project is in a good place and what comes first.
2. The issues by severity, with links.
3. The result of each pillar, with the items that were not applicable or not run and why.
4. The number of Low findings that you left out, and proposals for the checklist.

With no findings, say "The codebase needs no changes", list what you checked and file nothing. Say that the results are a draft that a person should verify. Then stop.
