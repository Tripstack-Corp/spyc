# Worktrees, claims, and scope coordination

**Never run `git worktree`.** spyc owns worktree lifecycle so it can archive your
uncommitted work to its graveyard before removing anything, refuse to delete a
tree another session claimed, and keep its own columns consistent. Shelling out
bypasses all three.

## Creating one

```
create_worktree(branch, base?, open?)  →  {branch, path, commit}
```

- Existing branch is reused; otherwise it is created off `base` (default: the
  repo's default branch). `commit` is where the worktree starts. A `base` that
  names no commit, or several (a short hash, or a branch and a tag of one name),
  is refused. `HEAD` is that of `project_home`, not of your own worktree: name
  your branch to start from it.
- Lands in a sibling `<repo>.worktrees/<branch>/`, always anchored on the **main**
  repo even when called from inside a linked worktree.
- The repo is your project's: `project_home`'s, else your own pane's for a
  project outside any repo. Never the directory the user is browsing, which
  could be anything on their system. `list_worktrees` lists the same repo, and
  a relative path given to the other worktree tools resolves against
  `project_home` (a project with no home: its start dir).
- `open: true` also opens it in column b and focuses it, so you can work there
  immediately. Without it, the tree exists but the user's view doesn't move.
- Errors if the branch is already checked out elsewhere.

**Then pass that returned `path` as `root`** to every read tool while you work
there. This is the step people forget; without it you keep reading the user's
column.

## The PR flow this exists for

Setting up isolated work:

1. `create_worktree(branch, open: true)` — never `git checkout -b` in the main
   checkout
2. edit, and run the project's gate before committing
3. commit, push, open the PR
4. after it merges: `remove_worktree(path)`

Some repos hard-enforce this with a hook that blocks edits to the main checkout.
If an edit is rejected for that reason, the fix is a worktree, not a workaround.

## Listing and safety signals

```
list_worktrees()
```

Per tree: branch, dirty counts, which is current, ahead/behind the base,
**`merged`** (the safe-to-remove signal), whether it is `locked` (claimed by
another session), and when it was last `updated`. Read `merged` before proposing
a teardown; `updated` tells a stale tree from one in use.

## Removing one

```
remove_worktree(path)      # safe by default
clean_worktree(path)       # same, explicit about archiving
```

Safe-by-default means, in order: archive untracked + uncommitted changes to
spyc's graveyard (recoverable), remove the worktree, then delete the branch
**only if it is merged**. An unmerged branch's ref is kept deliberately — it is
the backup of your commits.

Refuses a worktree claimed by another session; release it first. A spyc column
sitting inside the tree is reset to `project_home` rather than refusing.

### The squash-merge gotcha

With squash merges, the branch's own commit is **not** an ancestor of the squashed
commit on main. So `remove_worktree`'s ancestry check reports
`kept branch '<name>' (1 commit not in base)` even though the content shipped.
That is conservative, not wrong.

`git_diff(base: "main", root: <worktree>)` shows what the branch carries: every
file it touched since it left `main`, committed or not. To confirm that really
landed before deleting the ref, compare only those files with `main`:

```
git diff -z --name-only $(git merge-base <branch> main) <branch> |
  xargs -0 git diff --stat <branch> main --     # empty output == landed
git branch -D <branch>
```

A whole-tree `git diff <branch> main` is the wrong check: if the PR was brought
up to date on the server (`gh pr update-branch`), the local ref lacks what that
merged in, so the diff lists other people's changes and is never empty. The
names are NUL-separated so a path with a space survives; don't collect them in a
shell variable first, since zsh passes an unquoted variable as one argument.

Check the diff first. Don't force-delete on the assumption that a merged PR means
a merged ref.

## Claims (leases between sessions)

```
claim_worktree(path, reason)
release_worktree(path)
```

A claim is advisory but honoured by `remove_worktree`, which refuses a claimed
tree. Claim one when you'll be working in it across several turns so a parallel
agent doesn't tear it out from under you.

A claim never replaces another. A tree someone else claimed is refused, with
their reason; claim another tree, or ask. A tree you claimed already, from the
same tab, answers that you have it. A claim spyc can't place (made by
`git worktree lock`, or from a connection with no tab) is refused too.
`release_worktree` takes away anyone's claim, as a crashed agent leaves one
behind, and says whose it was: release another's only when it is no longer
used.

## Scope registry (merge coordination)

Separate from worktree claims: this is about *files*, and it is the mechanism for
not colliding with other agents.

```
register_scope(paths, intent="editing"|"merging", pr?, note?)
  → {claim_id, conflicting_merges}
list_scopes()
wait_for_scope_clear(paths, timeout_ms?)   # blocks
release_scope(id)                          # the `claim_id` you got
```

- Declare **before** touching or merging files. The returned
  `conflicting_merges` tells you immediately whether someone is mid-merge on
  paths you care about.
- The same paths with the same intent, claimed again from your tab, renew the
  claim you have: `renewed: true` and the same id. There is no older one to
  release. Release it only when you, and any subagent of yours that claimed
  the same paths, are done with them.
- `intent: "merging"` is the stronger claim — `wait_for_scope_clear` blocks only
  on other owners' `merging` claims, not on `editing` ones.
- `wait_for_scope_clear` parks in spyc's event loop (no busy-wait). Default
  timeout 5 minutes, capped at 10. Your other calls are answered while it waits.
- Claims are in-memory but session-persisted, so they survive `spyc -r`.
- Auto-released when your tab closes; still call `release_scope` when you finish,
  so a long-lived tab doesn't hold a stale claim.

Inspect the registry in-TUI with `:agent list` / `:agent registry`.
