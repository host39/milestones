# Review Checklist

The items for the [review](SKILL.md). Most of them are the numbered rules that the code was written by, so they stand in one place only. Each numbered rule there is one item, and it fails on its own "Fails when". The items on this page exist only for a review.

| Pillar | Go through | Leave out when |
| --- | --- | --- |
| [Behavior](#behavior) | The item below | It is a full review |
| [Architecture](#architecture) | `ARC` in [ARCHITECTURE](../code-quality/ARCHITECTURE.md) and the items below | There is no code |
| Code quality | `QLT` in [code quality](../code-quality/SKILL.md), `ENG` in [ENGINEERING](../code-quality/ENGINEERING.md), `NAM` in [NAMING](../code-quality/NAMING.md) with its searches, and the file of each [stack](../code-quality/SKILL.md#pick-the-stack) in use | Never |
| [Security](#security) | [Area checks](../security-check/CHECKS.md) for the areas that exist, and the items below | Never |
| [Data safety](#data-safety) | `DAT` in [ENGINEERING](../code-quality/ENGINEERING.md) and the items below | Nothing is stored for people |
| Performance | [PERFORMANCE](../code-quality/PERFORMANCE.md), with its checks for the parts that exist | Never |
| [Compatibility](#compatibility) | The items below | Never |
| [Tests](#tests) | `TST` in [ENGINEERING](../code-quality/ENGINEERING.md) and the items below | There is no code |
| [Documentation](#documentation) | The items below | Never |

When one problem fails several items, file it once under the most specific one and name the others in the issue.

In a pull request review, take only the items that the diff can break. Check there too that each commit and the title follow [Conventional Commits](../ship-change/SKILL.md#commit-history).

In a full review, the naming and size rules are searched and not read. The commands in [NAMING](../code-quality/NAMING.md#search-the-change) compare with the default branch, so set `base=$(git hash-object -t tree /dev/null)` to cover all code, and leave out test files. ENG-17 fails there without its last part, because there is no change to compare with. File at most one issue for naming and one for size, each with the worst places and five for each rule at most. The issue is done when those are fixed. The other hits are accepted, and a later review does not file them again.

## Behavior

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-01** The change does what was asked and breaks nothing | Name the outcome, the assumptions and the failures that matter from the ticket or the request. Read the existing tests and reproduce a suspected regression where you can | A point of "Done When" is not met, the result is wrong for a real input, or something that worked before no longer works |

## Architecture

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-02** The design covers the idea | Put each ability and rule of `docs/IDEA.md` next to the part that serves it | An ability has no part, or a part serves nothing in the idea |
| **REV-03** The code follows the design | Compare the packages, dependencies, data flow and decisions of `docs/ARCHITECTURE.md` with the manifests and the code | The two differ, whichever is right |
| **REV-04** The design is the right one for the idea | For each priority and constraint, ask what a simpler or more common design would do | You can name a priority or constraint of the idea that is missed today, with a measurement or an example, and another design that would meet it. A newer or nicer tool is no reason |

- What belongs to an open step of the roadmap, or stands under "Later" in the idea, is not a finding.
- An issue for REV-03 says whether the code or the document has to change. The idea or a decision record settles it. When neither does, it gets the `human-blocked` label.
- When the documents are missing, that is one finding with the `human-blocked` label, because only the owner knows the idea. Then check the code against the [rules](../code-quality/ARCHITECTURE.md) alone and do not guess the idea.

## Security

A review is one bounded pass. A full review leaves the attacks out.

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-05** The threats are known | [Model the threats](../security-check/SKILL.md#model-the-threats) for the entry points in scope | An entry point skips the check of the caller or the owner without a good reason, or nobody can say who may reach it. Sign-in and a health answer have such a reason |
| **REV-06** The tools are clean | [Run the tools](../security-check/SKILL.md#run-the-tools) | An advisory in code that the project reaches, a real secret in the tree or the history, or another confirmed hit is still open and has no written reason with a review date |
| **REV-07** Each area holds | Mark each area as in scope or not, then go through its checks | A check of an area in scope fails |

Read the code first. To prove a security finding, start the application only when the repository describes a local setup and the finding would be High or Critical. REV-18 starts it as the guide says. Use a disposable database and invented accounts each time. Never test against a deployment, a configured database or real secrets.

## Data Safety

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-09** Nothing disappears by surprise | List every way in which each kind of record can be deleted or replaced. Look at people, cascades, sync, imports, jobs, time limits and migrations | One of them removes something that nobody asked to remove and that no message or document names |
| **REV-10** Work survives failures | For each main flow that saves something, follow a lost answer, a half-finished write, a repeated request, a second device and a restart. Look for the test of each | Work is lost or doubled without an error that the person sees |
| **REV-11** Old data stays readable | Read the last changes of the stored format and the migrations | A record of a running installation can no longer be opened, or loses a field |

## Compatibility

Read the version and the releases first. The [compatibility rule](../code-quality/COMPATIBILITY.md) decides what applies.

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-12** Before 1.0.0, no baggage | Search for `legacy`, `deprecated`, `compat`, `shim`, `no longer`, `removed` and names of earlier designs | Code, a setting, a test or a document only serves an earlier version or an idea that was given up |
| **REV-13** From 1.0.0, no broken promise | Compare public contracts, stored formats, settings and commands with the last release | A user of the last release has to change something, the major version did not rise, and no commit since that release marks the change as breaking with `!` or `BREAKING CHANGE`. The raise itself waits for the owner |
| **REV-14** Versions follow the rule | Compare the version files, tags and the changelog | They disagree, or the raise does not match [Semantic Versioning](https://semver.org/spec/v2.0.0.html) |

Before 1.0.0, a missing alias, fallback or upgrade path in code is no finding by itself. Data is different. REV-11 holds at every version, unless the owner agreed to the loss. A conversion that runs once, or an export and import, is enough. When nobody can say whether an installation is running, mark REV-11 as not run and ask the owner.

## Tests

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-15** Main flows are covered | Put each flow and rule of the idea next to its test. Use the coverage report of the project when it has one | A main flow, a rule of the domain or its most likely failure has no test |
| **REV-16** The tests can fail | In a scratch copy, break the five rules that matter most, one at a time. Build again and run every suite that can reach the rule, also the one of a client in another language | All suites stay green for one of them |
| **REV-17** The tools see all code | Compare the jobs of CI with the workspaces, languages, build targets and features of the project | No job lints and tests some code, such as a part that is only compiled for another target |

A percentage alone is no finding. An untested rule is.

## Documentation

| Item | How to check | Fails when |
| --- | --- | --- |
| **REV-18** The guides work | Follow the setup and install guide in a fresh copy, as far as the machine allows | A step fails or a needed step is missing |
| **REV-19** The documents are true | Look up each command, setting, route, path and link that they name | One does not exist, or a required setting is in no document |
| **REV-20** A stranger can use it | Look for what it is, how to install and update it, and how to back up and restore the data | One of them is missing and applies |
| **REV-21** Agents get the truth | In the fresh copy of REV-18, run the commands of `CLAUDE.md` that build, check or start something. Only look up the ones that update, migrate, deploy, release or delete. Compare its rules with the code | A command fails because of the repository and not because of the machine, a command that you looked up does not exist, or a rule contradicts the code |
