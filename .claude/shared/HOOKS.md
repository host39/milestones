# Git Branch Protection

`pre-push` refuses requests to delete remote `main` or a known default branch. If the default is unknown, it refuses branch deletions. It reads local Git metadata and lets ordinary pushes through without a remote lookup.

The hook checks the destination remote's cached HEAD, such as `refs/remotes/origin/HEAD`, and the optional `remote.<name>.rulebookDefaultBranch` setting. It protects both names when they differ. Set the default explicitly or refresh the cached HEAD. Replace `origin` and `trunk` with the remote and its actual default branch where they differ.

```sh
git config --local remote.origin.rulebookDefaultBranch trunk
```

```sh
git fetch origin
git remote set-head origin --auto
```

## Install the Push Hook

For a repository without an existing hook setup, copy `pre-push` into a `hooks/` directory, keep it executable, and configure Git locally.

```sh
git config --local core.hooksPath hooks
```

For an existing setup, keep its hooks path and integrate this check into its `pre-push` hook. For Husky, copy `pre-push` to `.husky/pre-push` if that file is absent. If it already exists, copy the script to an unused path such as `.husky/protect-branches` and put the following after the existing setup lines and before the existing checks. The existing checks still receive the original arguments and input.

```sh
push_refs=$(mktemp) || exit 1
trap 'rm -f "$push_refs"' 0
cat >"$push_refs" || exit 1
sh .husky/protect-branches "$@" <"$push_refs" || exit 1
exec <"$push_refs" || exit 1
rm -f "$push_refs" || exit 1
trap - 0
```

## Delete a Merged Local Branch

Copy the executable `delete-merged-branch` into the repository and run it from a checkout with one local branch name. It protects `main` and both default names known for `origin`. It verifies ancestry into the local default branch, preferring the configured name, and uses `git branch -d`.

```sh
./hooks/delete-merged-branch topic
```

Local hooks can be bypassed. Enable branch deletion protection on the Git host where enforcement is required.
