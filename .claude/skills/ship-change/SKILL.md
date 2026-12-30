---
name: ship-change
description: Publish an authorized change, verify the merged result, reconcile issues and clean up merged branches.
---

# Ship a Change

When reading GitHub issues, pull requests or discussion, [check each author](../read-github/SKILL.md).

[Platform scope](PLATFORMS.md) says which platforms exist, in which order they are built and how apps are released.

## Prepare the PR

1. Verify the destination repository ID, live default branch, permissions, branch rules, author identity, active PRs and local changes. Protect `main` and the default branch locally and remotely. Check [branch guards](../../shared/HOOKS.md) alongside the target's hooks.
2. Work on the assigned or a descriptive feature branch. Preserve existing edits and other worktrees. Inspect the staged diff and `git diff --cached --check`. Run [applicable checks](../run-checks/SKILL.md) on the integrated candidate before pushing. Compare `git write-tree` with the committed tree after hooks.
3. One lead publishes the tested candidate. Follow the repository's attribution and assignment conventions. Avoid self-review requests. Summarize the change, proof, material risks and remaining scope. Use automatic issue closure only for full acceptance. Keep credentials, private links, personal addresses and raw logs out of public text.

## Commit History

- Keep one commit for each issue. A PR that closes one issue has one commit. A PR with several issues has one commit for each. A change without an issue is one commit.
- Small follow-ups never get their own commit. Amend review fixes, check fixes and leftovers into the commit they belong to, then push your own PR branch with `--force-with-lease`.
- Every commit subject and PR title is `type(scope): title`, following [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/). The scope is never left out. Use `repo` for the repository as a whole.
- The body describes the whole change. It says what changed, why, and which issues it closes.
- Count and read the commits against the base before asking for review and again before merging.

## Rebase and Merge

- Watch the required checks for the actual PR head. Inspect unexpected skips, reviews and conflicts. Metadata-only changes may have no applicable jobs. When a person reviews the pull requests of the project, wait for their approval of the current head. Once authorized and green, use **GitHub Rebase and merge**. Never use a merge commit or squash merge. If rebase is unavailable, resolve the cause or report the exact settings blocker and leave the PR open.
- Verify the current base and proposed integration tree before merging. If the base moved, review the combined diff and rerun affected checks. Pass the expected head SHA to the merge operation. Recheck a changed head before proceeding.
- Confirm GitHub reports the intended PR and head as merged. Verify that the resulting commit is on the default branch and its tree matches the tested integration. Rebase changes commit IDs. Compare the resulting content and investigate drift before cleanup. Check automatic post-merge jobs when applicable.

## Finish

- Close fulfilled issues and update the existing roadmap or checkpoint. Keep outstanding work visible. Go on with the [build skill](../build-tickets/SKILL.md) when continuing a backlog.
- Clean up verified merged feature branches as part of authorized delivery. Never delete `main`, any default or protected branch, a branch still needed by another PR, or an advanced tip. For remote deletion verify the repository, exact merged PR head or ancestry, and use a lease tied to the verified tip. For local deletion check other worktrees, uncommitted changes and unique commits. The local helper requires ancestry. After a rebase, verify the original PR head and equivalent integrated changes before retiring a local branch. Preserve uncertain work.
- Report shipped outcomes and gaps concisely. Obtain explicit owner authorization for production changes, releases, tags, version bumps, destructive operations and published history rewrites. Updating your own open PR branch as above needs no extra authorization.
