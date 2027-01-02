//! Git worktree list / add / remove on gix (gitoxide) plumbing + `std::fs`.
//!
//! gix has no high-level `worktree add` / `worktree remove`, so create and
//! remove are hand-rolled to reproduce exactly what `git worktree` writes:
//! the admin dir under `<common_dir>/worktrees/<name>/` (with `gitdir`,
//! `commondir`, `HEAD`, `index`), the worktree's `.git` *gitfile*, the
//! branch ref, and the checkout of the branch's tree into the new worktree.
//! `list` walks `repo.worktrees()` and emits the MAIN worktree first to
//! match `git worktree list --porcelain` ordering (the `git_state.rs`
//! "← current" marker lines up against that order).
//!
//! The `Worktree` shape is the facade's public output so the `W l` pager
//! formatting and the `W d` removal flow in `app/` stay untouched.
//!
//! ## Correctness
//!
//! This is data-affecting (it writes linked worktrees into real repos), so
//! the tests verify the hand-built worktree two ways: the real `git` binary
//! must register + list it (`git worktree list --porcelain` against the main
//! repo), and gix must open it and report a clean status + the right HEAD.
//! (The worktree *internals* are checked via gix in-process rather than a
//! spawned `git`: a child `git` needs a valid process CWD at startup, which
//! the parallel test suite's global-CWD thrash can leave deleted — gix
//! tolerates that, a spawned `git` does not.)

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

mod base;

use base::commit_at;
pub use base::names_a_commit;

/// A parsed git worktree entry.
pub struct Worktree {
    pub path: PathBuf,
    /// Short commit hash.
    pub head: String,
    /// Branch name, "(detached)", or "(bare)".
    pub branch: String,
    /// The repo's MAIN worktree (git's term) — the checkout at the common dir,
    /// not a linked one. The `branch` column names whatever is checked out
    /// there, so this is the only thing that identifies the main worktree once
    /// it holds a feature branch. False for a bare repo's entry: it has no
    /// working tree at all, and its row already reads `(bare)`.
    pub primary: bool,
    /// Its own git directory, where its `HEAD` and index are: the repository's
    /// for the main worktree, `<common_dir>/worktrees/<name>` for a linked one.
    pub git_dir: PathBuf,
}

/// Short-7 commit prefix for a repo's HEAD, or empty if HEAD can't resolve
/// (an unborn HEAD on a fresh worktree, say). Matches `git`'s `--short`
/// default width used by the porcelain `HEAD` line truncation.
fn head_short(repo: &gix::Repository) -> String {
    repo.head_id()
        .map_or_default(|id| id.to_hex_with_len(7).to_string())
}

/// Branch display for a repo's HEAD: the short branch name (`main`) for an
/// attached HEAD, or `"(detached)"` when HEAD points straight at a commit.
fn head_branch_label(repo: &gix::Repository) -> String {
    match repo.head_name() {
        Ok(Some(name)) => name.shorten().to_string(),
        _ => "(detached)".to_string(),
    }
}

/// What `HEAD`'s file names in a repository whose refs are in reftable, where
/// the real `HEAD` is: a branch that can't be.
const REFTABLE_HEAD: &str = "refs/heads/.invalid";

/// How many branches, each pointing at the next, git follows from `HEAD`.
const MOST_POINTERS: usize = 5;

/// The commit and branch of the linked worktree whose git directory is
/// `git_dir`, as [`head_short`] and [`head_branch_label`] give them, read from
/// that directory and `repo`, any checkout of the repository. `None` for a
/// `HEAD` on neither a branch nor a commit, or on [`REFTABLE_HEAD`].
///
/// It looks at nothing in the worktree's folder, which may be on a disk that
/// doesn't answer. Opening the worktree does: gix asks who owns it.
fn linked_head(repo: &gix::Repository, git_dir: &Path) -> Option<(String, String)> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim_end();
    if let Ok(id) = gix::ObjectId::from_hex(head.as_bytes()) {
        let short = id.to_hex_with_len(7).to_string();
        return Some((short, "(detached)".to_string()));
    }
    let name = head.strip_prefix("ref:")?.trim_start();
    if name == REFTABLE_HEAD {
        return None;
    }
    let mut name = name.to_owned();
    // A branch may point at another, which is then the one checked out.
    for _ in 0..=MOST_POINTERS {
        let branch = name.strip_prefix("refs/heads/")?;
        let found = repo.find_reference(name.as_str()).ok();
        let points_at = found.as_ref().and_then(|found| {
            let target = found.target();
            target.try_name().map(|name| name.as_bstr().to_string())
        });
        if let Some(points_at) = points_at {
            name = points_at;
            continue;
        }
        let commit = found.and_then(|branch| branch.into_fully_peeled_id().ok());
        let short = commit.map_or_default(|id| id.to_hex_with_len(7).to_string());
        return Some((short, branch.to_string()));
    }
    None
}

/// The commit and branch of the linked worktree `proxy` is of, through its own
/// view, which resolves them even if the checkout was moved away.
fn opened_head(proxy: gix::worktree::Proxy<'_>) -> Option<(String, String)> {
    let own = proxy.into_repo_with_possibly_inaccessible_worktree().ok()?;
    Some((head_short(&own), head_branch_label(&own)))
}

/// Whether `dir` is inside a repository [`list`] and [`create`] can open: the
/// upward `gix::discover` both make, so a `.git` gix can't open as a repo
/// doesn't count.
pub fn in_repo(dir: &Path) -> bool {
    gix::discover(dir).is_ok()
}

/// The main checkout of the repository whose shared git directory is
/// `common_dir`, and its folder. `None` for a bare repository.
fn main_of(common_dir: &Path) -> Option<(gix::Repository, PathBuf)> {
    let main = gix::open(common_dir).ok()?;
    let workdir = main.workdir()?.to_path_buf();
    Some((main, workdir))
}

/// The folder of the main checkout of the repository `dir` is in. `None` with
/// none on disk, as in a bare repository.
pub fn main_checkout(dir: &Path) -> Option<PathBuf> {
    let repo = gix::discover(dir).ok()?;
    let common_dir = std::fs::canonicalize(repo.common_dir()).ok()?;
    let (_, workdir) = main_of(&common_dir)?;
    workdir.is_dir().then_some(workdir)
}

/// List the repo's worktrees, MAIN first then linked ones (matching
/// `git worktree list --porcelain` ordering so the "← current" marker in
/// `git_state.rs` lines up). `None` if `dir` isn't inside a repository.
///
/// Uses `gix::discover` (walks up to the enclosing repo) rather than
/// `gix::open` (strict — repo must be *at* `dir`): callers pass the user's
/// listing dir, so browsing `repo/src/` must still resolve the repo, matching
/// the upward discovery the prior `git worktree list` subprocess inherited.
///
/// No linked worktree's folder is looked at, but for one whose `HEAD`
/// [`linked_head`] can't tell.
pub fn list(dir: &Path) -> Option<Vec<Worktree>> {
    list_opening(dir, &opened_head)
}

/// [`list`], reading through `opened` the commit and branch of a worktree that
/// [`linked_head`] can't tell.
fn list_opening(
    dir: &Path,
    opened: &dyn Fn(gix::worktree::Proxy<'_>) -> Option<(String, String)>,
) -> Option<Vec<Worktree>> {
    let repo = gix::discover(dir).ok()?;
    let mut worktrees = Vec::new();

    // The main worktree isn't in `repo.worktrees()` (linked only) but git lists
    // it first. Resolve it from the shared common dir, NOT `repo.workdir()`:
    // discovery from inside a linked worktree opens that worktree, so workdir()
    // would list the current linked worktree as main and drop the real one.
    // Canonicalize first — gix can hand back a CWD-relative `common_dir`.
    let common_dir = std::fs::canonicalize(repo.common_dir())
        .unwrap_or_else(|_| repo.common_dir().to_path_buf());
    match main_of(&common_dir) {
        Some((main, workdir)) => worktrees.push(Worktree {
            path: workdir,
            head: head_short(&main),
            branch: head_branch_label(&main),
            primary: true,
            git_dir: common_dir,
        }),
        // Bare repo: no main working tree, but git still lists the bare
        // entry first. Keep the "(bare)" label the callers expect.
        None => worktrees.push(Worktree {
            path: common_dir.clone(),
            head: head_short(&repo),
            branch: "(bare)".to_string(),
            primary: false,
            git_dir: common_dir,
        }),
    }

    for proxy in repo.worktrees().ok()? {
        let path = proxy
            .base()
            .unwrap_or_else(|_| proxy.git_dir().to_path_buf());
        let git_dir = proxy.git_dir().to_path_buf();
        let (head, branch) = linked_head(&repo, &git_dir)
            .or_else(|| opened(proxy))
            .unwrap_or_else(|| (String::new(), "(detached)".to_string()));
        worktrees.push(Worktree {
            path,
            head,
            branch,
            primary: false,
            git_dir,
        });
    }

    if worktrees.is_empty() {
        None
    } else {
        Some(worktrees)
    }
}

/// Serialize worktree mutations across the whole test process.
///
/// gix acquires `<admin>/index.lock` and loose-ref locks with
/// `Fail::Immediately` while building or tearing down a worktree. The parallel
/// test runner starts many worktree-mutating tests at once, and on a loaded CI
/// filesystem their lock lifecycles overlap enough that an acquire fails
/// outright — an intermittent flake with no production analogue, since spyc
/// drives worktree ops one at a time through its single update loop + the
/// off-thread worktree worker. Holding this mutex for the whole mutation means
/// at most one worktree is built or removed at a time under test,
/// deterministically. Compiled out of release builds (`cfg(test)`), so
/// production keeps its lock-free path plus the transient-contention retry in
/// [`write_index_with_lock_retry`]. Poison is recovered so one panicking test
/// can't wedge every other worktree test behind it.
#[cfg(test)]
fn serialize_worktree_mutation() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Create a new worktree under a per-repo `<repo>.worktrees/` dir next to
/// the working-tree root (`<repo_parent>/<repo>.worktrees/<branch>`): use an
/// EXISTING branch `<branch>` if present, else create it at `base` (a ref/rev,
/// typically the repo's default branch), or HEAD when `base` is `None`. A
/// `base` that names no one commit is an error, whether or not there is a
/// `<branch>`, and nothing is made.
pub fn create(dir: &Path, branch: &str, base: Option<&str>) -> std::io::Result<Created> {
    #[cfg(test)]
    let _serial = serialize_worktree_mutation();
    // `gix::discover` (not `gix::open`) so adding from a repo subdirectory
    // resolves the enclosing repo and anchors the new worktree on its root,
    // matching `git worktree add` from anywhere in the tree.
    let repo =
        gix::discover(dir).map_err(|e| std::io::Error::other(format!("open repo: {e:#}")))?;

    // Canonicalize up front: gix returns paths relative to the CWD it captured
    // at open, and a relative `gitdir:` in the persisted worktree gitfile makes
    // git resolve it against the worktree and miss.
    let common_dir = std::fs::canonicalize(repo.common_dir())?;
    // Anchor `.worktrees/` on the MAIN worktree root, not whatever enclosing
    // worktree `dir` was discovered from — else adding from inside a linked
    // worktree nests the new one under it (#511). The common dir is shared by
    // every worktree, so opening it always yields the main repo view.
    let root = if let Some(workdir) = gix::open(&common_dir)
        .ok()
        .and_then(|main| main.workdir().map(std::path::Path::to_path_buf))
    {
        // Non-bare: the main worktree root, canonicalized (absolute persisted paths).
        std::fs::canonicalize(workdir)?
    } else {
        // Bare repo: derive the root from the (canonical) git dir and place
        // worktrees beside it, matching `git worktree add`. Strip a `.git`
        // basename or `.git` extension; otherwise the git dir is the root.
        let cd = common_dir.as_path();
        if cd.file_name() == Some(std::ffi::OsStr::new(".git")) {
            cd.parent().unwrap_or(cd).to_path_buf()
        } else if cd.extension() == Some(std::ffi::OsStr::new("git")) {
            cd.with_extension("")
        } else {
            cd.to_path_buf()
        }
    };

    // Group worktrees under a per-repo `<repo>.worktrees/` sibling dir so they
    // don't clutter the parent or collide with same-named siblings.
    let parent = root.parent().unwrap_or(&root);
    let repo_name = root.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    let target = parent.join(format!("{repo_name}.worktrees")).join(branch);

    if target.exists() && std::fs::read_dir(&target).is_ok_and(|mut d| d.next().is_some()) {
        return Err(std::io::Error::other(format!(
            "'{}' already exists and is not empty",
            target.display()
        )));
    }

    // Resolve / create the branch ref, yielding the commit to check out.
    let full_ref = format!("refs/heads/{branch}");
    let commit_id = resolve_or_create_branch(&repo, &common_dir, &full_ref, branch, base)?;

    // Refuse if the branch is already checked out in another worktree
    // (matches `git worktree add`).
    if let Some(existing) = list(dir) {
        for wt in &existing {
            if wt.branch == branch && wt.path != target {
                return Err(std::io::Error::other(format!(
                    "'{branch}' is already checked out at '{}'",
                    wt.path.display()
                )));
            }
        }
    }

    // The tree to materialize is the branch commit's tree.
    let tree_id = repo
        .find_commit(commit_id)
        .map_err(|e| std::io::Error::other(format!("find commit: {e:#}")))?
        .tree_id()
        .map_err(|e| std::io::Error::other(format!("commit tree: {e:#}")))?
        .detach();

    // Pick the admin dir name (dedupe like git: name, name1, name2, …).
    let worktrees_root = common_dir.join("worktrees");
    let name = unique_admin_name(&worktrees_root, branch);
    let admin_dir = worktrees_root.join(&name);

    materialize_worktree(repo, tree_id, &target, &admin_dir, branch)?;

    Ok(Created {
        path: target,
        commit: commit_id.to_hex().to_string(),
    })
}

/// A worktree [`create`] made, and the commit it is at.
pub struct Created {
    pub path: PathBuf,
    pub commit: String,
}

/// [`create`], for a test that only needs the path.
#[cfg(test)]
pub fn add(dir: &Path, branch: &str, base: Option<&str>) -> std::io::Result<PathBuf> {
    create(dir, branch, base).map(|made| made.path)
}

/// Create the worktree + admin directories, check the branch tree out, and
/// write the admin files. On **any** failure, remove the partial directories
/// so a retry with the same branch name is possible — the non-empty-dir guard
/// in [`create`] would otherwise block it forever. (The branch ref, created
/// earlier, is intentionally left in place; an existing branch is reused on
/// retry.)
fn materialize_worktree(
    repo: gix::Repository,
    tree_id: gix::ObjectId,
    target: &Path,
    admin_dir: &Path,
    branch: &str,
) -> std::io::Result<()> {
    materialize_worktree_with(repo, tree_id, target, admin_dir, branch, &|| {})
}

/// [`materialize_worktree`], calling `mid_add` once the admin dir exists and
/// before the checkout starts: the window a concurrent prune lands in.
fn materialize_worktree_with(
    repo: gix::Repository,
    tree_id: gix::ObjectId,
    target: &Path,
    admin_dir: &Path,
    branch: &str,
    mid_add: &dyn Fn(),
) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    std::fs::create_dir_all(admin_dir)?;
    // Locked until built, as `git worktree add` does: `gitdir` is written last,
    // and a prune deletes an admin dir without one, and the emptied
    // `worktrees/` with it. `git commit`'s detached auto-maintenance runs that
    // prune, so any commit in the repo can land in this window.
    let locked = admin_dir.join("locked");
    let built = std::fs::write(&locked, "initializing").and_then(|()| {
        mid_add();
        checkout_and_write(repo, tree_id, target, admin_dir, branch)
    });
    if let Err(e) = built {
        let _ = std::fs::remove_dir_all(target);
        let _ = std::fs::remove_dir_all(admin_dir);
        return Err(e);
    }
    std::fs::remove_file(&locked).map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!("unlocking the new worktree {}: {e}", target.display()),
        )
    })
}

/// Build the worktree index from `tree_id`, check it out into `target`, write
/// the index to `admin_dir/index`, then write the four admin files git expects.
/// Separated from [`materialize_worktree`] so partial state can be cleaned up
/// if any step fails.
fn checkout_and_write(
    repo: gix::Repository,
    tree_id: gix::ObjectId,
    target: &Path,
    admin_dir: &Path,
    branch: &str,
) -> std::io::Result<()> {
    let mut index = repo
        .index_from_tree(&tree_id)
        .map_err(|e| std::io::Error::other(format!("index from tree: {e:#}")))?;
    index.set_path(admin_dir.join("index"));

    let checkout_opts = repo
        .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
        .map_err(|e| std::io::Error::other(format!("checkout options: {e:#}")))?;
    let objects = repo
        .objects
        .into_arc()
        .map_err(|e| std::io::Error::other(format!("object store: {e:#}")))?;
    let should_interrupt = AtomicBool::new(false);
    gix::worktree::state::checkout(
        &mut index,
        target,
        objects,
        &gix::progress::Discard,
        &gix::progress::Discard,
        &should_interrupt,
        checkout_opts,
    )
    .map_err(|e| std::io::Error::other(format!("checkout: {e:#}")))?;
    write_index_with_lock_retry(&mut index)?;

    write_admin_files(admin_dir, target, branch)
}

/// Write the worktree index, riding out transient contention on its lock file.
///
/// gix acquires `<admin>/index.lock` with `Fail::Immediately` — no internal
/// wait — so a contender that holds the lock for even a moment (a concurrent
/// gix operation in production, or the heavily-parallel test runner) makes a
/// `write` fail instantly rather than blocking. A bounded
/// exponential backoff (10 attempts, capped at 300ms/step, ~1.8s total) rides
/// out that transient contention on a loaded CI filesystem, while a genuinely
/// stuck lock still fails in bounded time instead of hanging (it is NOT
/// stomped — see `write_index_gives_up_on_a_stuck_lock_instead_of_hanging`).
/// Re-issuing `write` is safe: it re-serializes the same in-memory index and
/// re-acquires from scratch, so no partial state carries across attempts.
///
/// Only genuine contention is retried — see [`lock_contention_is_transient`].
/// Failures are reported with their whole source chain: the outer message is
/// just "Could not acquire lock for index file", which names neither the cause
/// nor the path, and that opacity is why three earlier rounds of widening this
/// retry could not tell contention from an IO failure.
#[expect(
    clippy::default_trait_access,
    reason = "gix::fs, the one path to SharedPermissions, is behind gix's unstable feature"
)]
fn write_index_with_lock_retry(index: &mut gix::index::File) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 10;
    const MAX_BACKOFF: std::time::Duration = std::time::Duration::from_millis(300);
    let mut backoff = std::time::Duration::from_millis(20);
    for attempt in 1..=ATTEMPTS {
        // Default permissions follow the umask, as gix does for a repository
        // without `core.sharedRepository`; `gix::fs` is unstable to name.
        match index.write(gix::index::write::Options::default(), Default::default()) {
            Ok(()) => return Ok(()),
            Err(e) if attempt < ATTEMPTS && lock_contention_is_transient(&e) => {
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
            Err(e) => {
                return Err(std::io::Error::other(format!(
                    "write index ({}): {}{}",
                    crate::words::counted(attempt, "attempt"),
                    crate::git::error_chain(&e),
                    describe_index_parent(index.path())
                )));
            }
        }
    }
    // The `attempt < ATTEMPTS` guard routes the final attempt's errors to the
    // catch-all above, so every path through the loop has already returned.
    unreachable!("write_index_with_lock_retry loop always returns")
}

/// Describe the state of the directory the index lock lives in, for a failure
/// message. Empty string when the directory is present and readable (the boring
/// case needs no words).
///
/// This exists to settle one specific recurring CI failure. `write index (1
/// attempt(s)): Could not acquire lock … -> No such file or directory … at
/// "<admin>/index.lock"` means nobody is holding the lock — the lock file's
/// PARENT is missing. That should be impossible: `materialize_worktree` calls
/// `create_dir_all(admin_dir)` before `checkout_and_write`, and the only thing
/// between them is a checkout into a disjoint directory. Three rounds of
/// retry-widening were spent on this while it was still being read as lock
/// contention, so the next occurrence should answer the question instead of
/// prompting a fourth guess: did the directory never get created, did it vanish,
/// or did an ancestor vanish (a tempdir cleaned early)?
///
/// Walks ancestors so a missing grandparent is distinguishable from a missing
/// admin dir — the two implicate completely different culprits.
fn describe_index_parent(index_path: &Path) -> String {
    let Some(parent) = index_path.parent() else {
        return format!(" [index path {} has no parent]", index_path.display());
    };
    match std::fs::read_dir(parent) {
        // Present and readable: not the directory's fault, say nothing.
        Ok(entries) => {
            let n = entries.count();
            if n == 0 {
                format!(" [{} exists but is empty]", parent.display())
            } else {
                String::new()
            }
        }
        Err(e) => {
            // Find the nearest ancestor that DOES exist — that boundary is the
            // useful fact.
            let existing = parent
                .ancestors()
                .find(|a| a.exists())
                .map_or_else(|| "(none)".to_string(), |a| a.display().to_string());
            format!(
                " [{} unreadable: {e}; nearest existing ancestor: {existing}]",
                parent.display()
            )
        }
    }
}

/// Whether a failed index write is worth another attempt.
///
/// A failure to take the lock has two unrelated causes: someone holds
/// `index.lock` (transient, retry), or the lock file could not be created at
/// all. Retrying the second — a missing parent directory, EPERM, ENOSPC — just
/// burns the whole backoff budget and then reports it as lock contention,
/// hiding the real fault. gix reports a held lock as an `AlreadyExists` IO
/// error in the chain, so only the IO kinds that describe *momentary*
/// unavailability are retried; every other failure fails fast.
fn lock_contention_is_transient(e: &gix::Error) -> bool {
    e.iter_errors()
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .any(|io| {
            matches!(
                io.kind(),
                std::io::ErrorKind::AlreadyExists
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
            )
        })
}

/// Resolve `full_ref` (`refs/heads/<branch>`) to its commit id. If the branch
/// doesn't exist yet, create it at `base` (a ref/rev — typically the repo's
/// default branch, so a new worktree starts off the trunk, NOT the asking
/// column's HEAD), or at HEAD when `base` is `None`. A `base` that names no one
/// commit is an error naming it and why, and nothing is created.
/// `common_dir` is the absolute shared git dir the loose ref is written under.
fn resolve_or_create_branch(
    repo: &gix::Repository,
    common_dir: &Path,
    full_ref: &str,
    branch: &str,
    base: Option<&str>,
) -> std::io::Result<gix::ObjectId> {
    let named = |base: &str| {
        commit_at(repo, base).map_err(|why| {
            std::io::Error::other(format!(
                "base '{base}' doesn't name one commit in this repository: {why:#}"
            ))
        })
    };
    let base = base.map(named).transpose()?;
    // `find_reference` checks both loose and packed refs. An existing branch is
    // checked out as-is — `base` only matters when CREATING the branch.
    if let Ok(mut existing) = repo.find_reference(full_ref) {
        return existing
            .peel_to_id()
            .map(gix::Id::detach)
            .map_err(|e| std::io::Error::other(format!("peel branch '{branch}': {e:#}")));
    }
    // Validate the ref name via gix (rejects path-traversal / invalid names)
    // before writing the loose ref by hand.
    gix::refs::FullName::try_from(full_ref)
        .map_err(|e| std::io::Error::other(format!("invalid branch name '{branch}': {e:#}")))?;
    let start_commit = match base {
        Some(commit) => commit,
        None => repo
            .head_id()
            .map_err(|e| std::io::Error::other(format!("resolve HEAD: {e:#}")))?
            .detach(),
    };
    // Write the loose ref directly (`<common_dir>/refs/heads/<branch>` = the
    // 40-hex commit + newline). We bypass gix's `repo.reference()` because it
    // writes a reflog with `force_create_reflog: false`, which fails to
    // *create* the new branch's reflog in some environments ("the reflog
    // could not be created or updated" — hit on CI but not locally). A loose
    // ref is just a file git + gix both read; the (optional) reflog is the
    // only thing skipped, and git recreates it on the next update.
    let ref_path = common_dir.join(full_ref);
    if let Some(parent) = ref_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&ref_path, format!("{}\n", start_commit.to_hex()))?;
    Ok(start_commit)
}

/// Pick the admin-dir name under `worktrees_root`: the basename, deduped the
/// way git does (`name`, then `name1`, `name2`, …) on collision.
fn unique_admin_name(worktrees_root: &Path, branch: &str) -> String {
    // Use the final path component of the branch as the base name, matching
    // git (a branch `feat/x` would key on `x`). For our callers `branch` is
    // already a leaf, but be defensive.
    let base = Path::new(branch)
        .file_name()
        .map_or(branch, |n| n.to_str().unwrap_or(branch));
    if !worktrees_root.join(base).exists() {
        return base.to_string();
    }
    let mut n = 1u32;
    loop {
        let candidate = format!("{base}{n}");
        if !worktrees_root.join(&candidate).exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Write the four admin files + the worktree's `.git` gitfile exactly as
/// `git worktree add` does (absolute paths, trailing newlines):
///   `<admin>/gitdir`   = `<target>/.git\n`
///   `<admin>/commondir`= `../..\n`
///   `<admin>/HEAD`     = `ref: refs/heads/<branch>\n`
///   `<target>/.git`    = `gitdir: <admin>\n`
/// (`<admin>/index` is written separately by the checkout step.)
fn write_admin_files(admin_dir: &Path, target: &Path, branch: &str) -> std::io::Result<()> {
    let target_dot_git = target.join(".git");
    std::fs::write(
        admin_dir.join("gitdir"),
        format!("{}\n", target_dot_git.display()),
    )?;
    std::fs::write(admin_dir.join("commondir"), "../..\n")?;
    std::fs::write(
        admin_dir.join("HEAD"),
        format!("ref: refs/heads/{branch}\n"),
    )?;
    std::fs::write(
        &target_dot_git,
        format!("gitdir: {}\n", admin_dir.display()),
    )?;
    Ok(())
}

/// Remove a worktree by path, replicating `git worktree remove <path>`:
/// refuse a dirty worktree (uncommitted/untracked changes), then delete both
/// the worktree dir and its admin dir under `<common_dir>/worktrees/<name>`.
/// The branch ref is left intact (git's `worktree remove` doesn't delete it).
pub fn remove(path: &Path) -> std::io::Result<Removal> {
    remove_inner(path, false)
}

/// Like [`remove`], but skips the *dirty* refusal — for safe-remove, which has
/// already archived the worktree's uncommitted/untracked content to the
/// graveyard. A *lease* (lock) is still honoured: `force` forces past dirt, not
/// past another session's claim — release it first.
pub fn remove_force(path: &Path) -> std::io::Result<Removal> {
    remove_inner(path, true)
}

/// What a removal left on disk.
#[derive(Debug, Default)]
pub struct Removal {
    /// Directories that couldn't be deleted whole, as a process still writes
    /// there or a folder in them is closed to the user: the worktree's
    /// renamed-aside copy, or the path itself when the writer recreated it.
    /// Git's view is already consistent by then.
    pub leftovers: Vec<PathBuf>,
}

/// Backoff between attempts to delete a renamed-aside worktree. A background
/// writer (rust-analyzer, cargo, an indexer) usually lets go within this.
const DELETE_RETRY_MS: [u64; 3] = [25, 75, 200];

fn remove_inner(path: &Path, force_dirty: bool) -> std::io::Result<Removal> {
    remove_inner_with(
        path,
        force_dirty,
        &|p| std::fs::remove_dir_all(p),
        &DELETE_RETRY_MS,
    )
}

fn remove_inner_with(
    path: &Path,
    force_dirty: bool,
    delete: &dyn Fn(&Path) -> std::io::Result<()>,
    retry_ms: &[u64],
) -> std::io::Result<Removal> {
    #[cfg(test)]
    let _serial = serialize_worktree_mutation();
    // Resolve the admin dir from the worktree's `.git` gitfile.
    let admin_dir = admin_dir_of(path)?;
    refuse_if_locked(&admin_dir)?;
    refuse_if_anothers(path, &admin_dir)?;

    // SAFETY: refuse a dirty worktree (uncommitted or untracked changes),
    // matching `git worktree remove` — unless the caller forces (safe-remove,
    // which archived the dirt first).
    if !force_dirty {
        super::removal_look::refuse_unless_clean(path)?;
    }

    tear_down(path, &admin_dir, delete, retry_ms)
}

/// Refuse `path` where its `.git` file names a part of the repository that
/// isn't its own to delete: a submodule's, or that of the worktree it is a copy
/// of. One that is gone is left to whoever opens the repository to say.
fn refuse_if_anothers(path: &Path, admin_dir: &Path) -> std::io::Result<()> {
    if !admin_dir.exists() {
        return Ok(());
    }
    let Ok(gitdir) = std::fs::read_to_string(admin_dir.join("gitdir")) else {
        return Err(std::io::Error::other(format!(
            "'{}' is not a linked worktree: {} belongs to no worktree",
            path.display(),
            admin_dir.display()
        )));
    };
    let named = admin_dir.join(gitdir.trim());
    let Some(first) = named.parent() else {
        return Ok(());
    };
    let same = |a: &Path, b: &Path| std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok();
    let holds_it = admin_dir_of(first).is_ok_and(|theirs| same(&theirs, admin_dir));
    if holds_it && !same(first, path) {
        return Err(std::io::Error::other(format!(
            "'{}' is a copy of the worktree {}: delete it like any other folder",
            path.display(),
            first.display()
        )));
    }
    Ok(())
}

/// [`refuse_if_anothers`] for the worktree at `path`.
pub fn refuse_unless_its_own(path: &Path) -> std::io::Result<()> {
    refuse_if_anothers(path, &admin_dir_of(path)?)
}

/// Give the worktree at `path` back the `.git` file that names `admin_dir`, so
/// that it can be looked at. A link there that leads nowhere is an error, as
/// the file would be made where it leads.
pub fn restore_git_file(path: &Path, admin_dir: &Path) -> std::io::Result<()> {
    let git_file = path.join(".git");
    if git_file.is_symlink() {
        return Err(std::io::Error::other(format!(
            "{} is a link that leads nowhere",
            git_file.display()
        )));
    }
    std::fs::write(git_file, format!("gitdir: {}\n", admin_dir.display()))
}

/// SAFETY (always, even under force): refuse a locked worktree, as git does.
/// spyc's `claim_worktree` lease writes the lock with an owner reason, so
/// surface it — a cooperating session sees WHO claimed it and why.
fn refuse_if_locked(admin_dir: &Path) -> std::io::Result<()> {
    if !is_locked(admin_dir) {
        return Ok(());
    }
    let claim = super::claim::Claim::of_admin_dir(admin_dir);
    let reason = claim.as_ref().map_or("", |c| c.reason.as_str());
    Err(std::io::Error::other(if reason.is_empty() {
        "worktree is locked (claimed); release it to remove it".to_string()
    } else {
        format!("worktree is locked (claimed): {reason}; release it to remove it")
    }))
}

/// Delete a worktree without ever leaving half of one (#327). Deleting in
/// place fails partway when something writes into `target/` mid-walk (macOS
/// `ENOTEMPTY`), and by then the `.git` gitfile is gone, the marker every
/// retry keys on. So the tree is renamed aside first (same parent, one atomic
/// rename), the admin dir goes next, and only then is the renamed copy
/// deleted. Git's view is consistent from the rename on; a failed delete
/// strands orphaned bytes, reported as leftovers.
fn tear_down(
    path: &Path,
    admin_dir: &Path,
    delete: &dyn Fn(&Path) -> std::io::Result<()>,
    retry_ms: &[u64],
) -> std::io::Result<Removal> {
    let moved = if path.exists() {
        let aside = aside_path(path)?;
        std::fs::rename(path, &aside).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("moving {} aside to delete it: {e}", path.display()),
            )
        })?;
        Some(aside)
    } else {
        None
    };
    if admin_dir.exists() {
        std::fs::remove_dir_all(admin_dir).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("removing git's admin folder {}: {e}", admin_dir.display()),
            )
        })?;
    }
    let mut leftovers: Vec<PathBuf> = moved
        .into_iter()
        .filter(|aside| delete_with_retry(aside, delete, retry_ms).is_err())
        .collect();
    // A writer using absolute paths (cargo, rust-analyzer) recreates `path`
    // under the rename. What it made was ours to delete; a `.git` means
    // something else now lives there, and that is never touched.
    if path.exists()
        && !path.join(".git").exists()
        && delete_with_retry(path, delete, retry_ms).is_err()
    {
        leftovers.push(path.to_path_buf());
    }
    Ok(Removal { leftovers })
}

/// Leftover paths for a message: comma-separated.
pub fn show_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A hidden sibling of `path` to rename it to before deleting.
fn aside_path(path: &Path) -> std::io::Result<PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(std::io::Error::other(format!(
            "can't remove {}: no folder above it",
            path.display()
        )));
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok(parent.join(format!(
        ".{}.spyc-removing-{}-{nanos}",
        name.to_string_lossy(),
        std::process::id()
    )))
}

fn delete_with_retry(
    dir: &Path,
    delete: &dyn Fn(&Path) -> std::io::Result<()>,
    retry_ms: &[u64],
) -> std::io::Result<()> {
    let mut result = delete(dir);
    for ms in retry_ms {
        if result.is_ok() || !dir.exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(*ms));
        result = delete(dir);
    }
    if dir.exists() { result } else { Ok(()) }
}

/// The admin dir of a worktree at `path` whose `.git` gitfile is gone: an
/// earlier removal that failed partway. Found by scanning the worktrees of the
/// repo `repo_hint` sits in for the admin entry whose `gitdir` names `path`.
pub fn stranded_admin_dir(path: &Path, repo_hint: &Path) -> Option<PathBuf> {
    let repo = gix::discover(repo_hint).ok()?;
    let worktrees = std::fs::canonicalize(repo.common_dir())
        .ok()?
        .join("worktrees");
    let want = canonical_even_if_missing(path);
    std::fs::read_dir(worktrees)
        .ok()?
        .flatten()
        .find_map(|entry| {
            let gitdir = std::fs::read_to_string(entry.path().join("gitdir")).ok()?;
            // git can be set to write it from here.
            let named = entry.path().join(gitdir.trim());
            (canonical_even_if_missing(named.parent()?) == want).then(|| entry.path())
        })
}

/// Finish removing a worktree whose `.git` is already gone, keyed on the admin
/// dir [`stranded_admin_dir`] found. The same teardown as [`remove_force`],
/// and a lease is still honoured.
pub fn finish_removal(path: &Path, admin_dir: &Path) -> std::io::Result<Removal> {
    #[cfg(test)]
    let _serial = serialize_worktree_mutation();
    refuse_if_locked(admin_dir)?;
    tear_down(
        path,
        admin_dir,
        &|p| std::fs::remove_dir_all(p),
        &DELETE_RETRY_MS,
    )
}

/// The branch an admin dir's `HEAD` names (`None` when detached).
pub fn admin_branch(admin_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(admin_dir.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// `path` canonicalized, or when it no longer exists, its parent canonicalized
/// with the name rejoined, so a deleted worktree still compares equal to the
/// path its admin dir recorded (macOS `/var` vs `/private/var`).
/// Whether the worktree whose admin dir (its resolved gitdir) is `admin_dir`
/// is locked: what [`remove`] refuses, and what the git segment's menu reads
/// to leave out `Space w d`.
pub fn is_locked(admin_dir: &Path) -> bool {
    admin_dir.join("locked").is_file()
}

fn canonical_even_if_missing(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => {
            std::fs::canonicalize(parent).map_or_else(|_| path.to_path_buf(), |p| p.join(name))
        }
        _ => path.to_path_buf(),
    })
}

/// Lock a worktree with git's own lock, giving `reason`, where it isn't
/// locked: [`super::claim::claim`] with no holder. `remove` (and `git
/// worktree remove`) refuse a locked worktree. Errors with `AlreadyExists`
/// if it is locked, and if `path` isn't a linked worktree.
#[cfg(test)]
pub fn lock(path: &Path, reason: &str) -> std::io::Result<()> {
    match super::claim::claim(path, reason, None)? {
        super::claim::Claimed::Made => Ok(()),
        super::claim::Claimed::Held(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
    }
}

/// Release a worktree lock (clear `<admin>/locked`). No-op if already unlocked.
#[cfg(test)]
pub fn unlock(path: &Path) -> std::io::Result<()> {
    super::claim::release(path).map(drop)
}

/// The lock reason if the worktree is locked, else `None`. `Some(String::new())`
/// for a worktree locked without a recorded reason. `None` for the main
/// worktree (no gitfile) or any non-worktree path.
pub fn lock_reason(path: &Path) -> Option<String> {
    super::claim::claim_of(path).map(|c| c.reason)
}

/// Resolve a worktree's admin dir from its `<path>/.git` gitfile
/// (`gitdir: <admin>\n`). Errors if `<path>` isn't a linked worktree (no
/// gitfile, or a real `.git` directory). A relative one, as git can be set to
/// write, is from `path`, and is made whole, as a removal moves `path` away.
pub(super) fn admin_dir_of(path: &Path) -> std::io::Result<PathBuf> {
    let gitfile = path.join(".git");
    let contents = std::fs::read_to_string(&gitfile)?;
    let rest = contents
        .lines()
        .find_map(|l| l.strip_prefix("gitdir:"))
        .ok_or_else(|| {
            std::io::Error::other(format!(
                "'{}' is not a linked worktree (no gitdir gitfile)",
                path.display()
            ))
        })?;
    let named = Path::new(rest.trim());
    if named.is_absolute() {
        return Ok(named.to_path_buf());
    }
    let whole = path.join(named);
    Ok(std::fs::canonicalize(&whole).unwrap_or(whole))
}

#[cfg(test)]
mod tests {
    use super::{add, list, lock, lock_reason, remove, remove_force, remove_inner_with, unlock};
    use crate::git::test_support::run_git;
    use std::path::{Path, PathBuf};

    /// Resolve a worktree's HEAD commit (full hex) via gix, IN-PROCESS.
    ///
    /// We validate the worktree *internals* (HEAD, clean status) through gix
    /// rather than a spawned `git`: a spawned `git` needs a valid process CWD
    /// at startup (`getcwd`), and under the suite's parallel global-CWD thrash
    /// (a sibling test's `set_current_dir` + tempdir-drop) that CWD can be
    /// *deleted*, breaking git ~1/9 of the time regardless of
    /// `current_dir`/`-C`/`GIT_DIR`. `gix::open` asks for the CWD too, but
    /// once and not at each start of a program. Real-`git` acceptance is still cross-checked via
    /// `git worktree list` against the MAIN repo (a real `.git` directory,
    /// which never raced).
    fn gix_head_sha(dir: &Path) -> String {
        gix::open(dir)
            .expect("gix open worktree")
            .head_id()
            .expect("worktree HEAD")
            .to_hex()
            .to_string()
    }

    /// The per-worktree gitdir a worktree's `.git` gitfile points at.
    fn admin_of(target: &Path) -> PathBuf {
        let gf = std::fs::read_to_string(target.join(".git")).expect("read gitfile");
        PathBuf::from(
            gf.lines()
                .find_map(|l| l.strip_prefix("gitdir:"))
                .expect("gitdir gitfile")
                .trim(),
        )
    }

    /// Build a main repo with two commits, canonicalized (macOS
    /// /var→/private/var so gix's absolute paths line up). The repo lives in
    /// a `repo/` subdir of its own tempdir so the worktree target (a SIBLING
    /// of the repo root, `<tempdir>/<branch>`) is unique per test — otherwise
    /// every test's `feature` worktree would collide in the shared `$TMPDIR`.
    fn init_repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
        let root = base.join("repo");
        std::fs::create_dir(&root).unwrap();
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(root.join("f.txt"), "v1\n").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("g.txt"), "g1\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "c1"]);
        std::fs::write(root.join("f.txt"), "v1\nv2\n").unwrap();
        run_git(&root, &["add", "f.txt"]);
        run_git(&root, &["commit", "-q", "-m", "c2"]);
        (tmp, root)
    }

    fn rev_parse(dir: &Path, rev: &str) -> String {
        run_git(dir, &["rev-parse", rev]).trim().to_string()
    }

    #[test]
    fn new_branch_starts_at_base_not_head() {
        let (_tmp, main) = init_repo();
        // HEAD moves to an OLDER commit (a feature branch off `main~1`), while
        // `main` stays at the newer tip — so "base vs HEAD" is observable.
        run_git(&main, &["checkout", "-q", "-b", "feature", "HEAD~1"]);
        let main_tip = rev_parse(&main, "main");
        let head_tip = rev_parse(&main, "HEAD");
        assert_ne!(main_tip, head_tip, "precondition: HEAD != main");
        // Create a worktree for a NEW branch based on `main`, not HEAD.
        add(&main, "wt", Some("main")).expect("add with base");
        assert_eq!(
            rev_parse(&main, "wt"),
            main_tip,
            "new branch must start at the base (main), not the checked-out HEAD"
        );
    }

    /// A `base` that names no commit is refused by its name, and makes neither
    /// a branch nor a directory: a mistyped one never starts from HEAD.
    #[test]
    fn a_base_that_names_no_commit_is_refused() {
        let (_tmp, main) = init_repo();
        for base in ["mian", "main:f.txt"] {
            let refused = add(&main, "wt", Some(base)).expect_err("a wrong base");
            assert!(refused.to_string().contains(base), "{refused}");
            assert_eq!(run_git(&main, &["branch", "--list", "wt"]), "", "{base}");
        }
        assert!(!main.with_file_name("repo.worktrees").exists());
    }

    /// Nor is a wrong one passed over where the branch is there already.
    #[test]
    fn a_wrong_base_is_refused_for_a_branch_there_is() {
        let (_tmp, main) = init_repo();
        run_git(&main, &["branch", "wt"]);
        let refused = add(&main, "wt", Some("mian")).expect_err("a wrong base");
        assert!(refused.to_string().contains("mian"), "{refused}");
        assert!(!main.with_file_name("repo.worktrees").exists());
    }

    /// A short hash that two commits have is refused, saying so.
    #[test]
    fn an_ambiguous_base_is_refused_as_ambiguous() {
        let (_tmp, main) = init_repo();
        let repo = gix::open(&main).unwrap();
        let by = gix::actor::Signature {
            name: "a".into(),
            email: "a@b".into(),
            time: gix::date::Time::default(),
        };
        let tree = repo.head_tree_id().unwrap().detach();
        let mut seen = std::collections::BTreeSet::new();
        let short = (0..).find_map(|n: u32| {
            let commit = gix::objs::Commit {
                tree,
                parents: Vec::new().into(),
                author: by.clone(),
                committer: by.clone(),
                encoding: None,
                message: n.to_string().into(),
                extra_headers: Vec::new(),
            };
            let id = repo.write_object(&commit).unwrap();
            let short = id.to_hex_with_len(4).to_string();
            (!seen.insert(short.clone())).then_some(short)
        });
        let short = short.unwrap();
        let refused = add(&main, "wt", Some(&short)).expect_err("two commits");
        let said = refused.to_string();
        assert!(
            said.contains(&short) && said.contains("ambiguous"),
            "{said}"
        );
        assert_eq!(run_git(&main, &["branch", "--list", "wt"]), "");
    }

    /// A name that a branch and a tag have for two commits is refused, as git
    /// refuses to start a branch there; the full name of either is a base, and
    /// so is the name once both have the same commit.
    #[test]
    fn a_name_that_is_a_branch_and_a_tag_is_refused_as_ambiguous() {
        let (_tmp, main) = init_repo();
        run_git(&main, &["branch", "v1", "main"]);
        run_git(&main, &["tag", "v1", "main~1"]);
        let refused = add(&main, "wt", Some("v1")).expect_err("two commits");
        let said = refused.to_string();
        assert!(
            said.contains("'v1'") && said.contains("ambiguous"),
            "{said}"
        );
        assert_eq!(run_git(&main, &["branch", "--list", "wt"]), "");
        for (branch, base, at) in [
            ("of-branch", "refs/heads/v1", "main"),
            ("of-tag", "refs/tags/v1", "main~1"),
        ] {
            add(&main, branch, Some(base)).expect(base);
            assert_eq!(rev_parse(&main, branch), rev_parse(&main, at), "{base}");
        }
        run_git(&main, &["tag", "-f", "v1", "main"]);
        add(&main, "wt", Some("v1")).expect("one commit");
    }

    #[test]
    fn a_base_may_be_any_name_of_a_commit() {
        let (_tmp, main) = init_repo();
        let old = rev_parse(&main, "main~1");
        run_git(&main, &["update-ref", "refs/remotes/origin/topic", &old]);
        let names = ["HEAD~1", "origin/topic", &old[..7], &old];
        for (n, base) in names.into_iter().enumerate() {
            let branch = format!("wt{n}");
            add(&main, &branch, Some(base)).expect(base);
            assert_eq!(rev_parse(&main, &branch), old, "{base}");
        }
        let gone = "0123456789abcdef0123456789abcdef01234567";
        add(&main, "wt", Some(gone)).expect_err("no such commit here");
        assert_eq!(run_git(&main, &["branch", "--list", "wt"]), "");
    }

    /// An annotated tag is a start point: the branch is at its commit.
    #[test]
    fn a_new_branch_starts_at_an_annotated_tags_commit() {
        let (_tmp, main) = init_repo();
        run_git(&main, &["tag", "-a", "v1", "-m", "v1", "HEAD~1"]);
        add(&main, "wt", Some("v1")).expect("a tag is a base");
        assert_eq!(rev_parse(&main, "wt"), rev_parse(&main, "main~1"));
    }

    #[test]
    fn add_from_inside_linked_worktree_anchors_on_main() {
        // The nesting bug: when the asking dir sits INSIDE an existing linked
        // worktree (e.g. a spyc column navigated into one), the new worktree
        // must still land as a SIBLING of the MAIN repo
        // (`<repo>.worktrees/<branch>`), not nested under the linked one
        // (`<linked>.worktrees/<branch>`).
        let (_tmp, main) = init_repo();
        let group = main.parent().unwrap().join("repo.worktrees");
        let wt1 = add(&main, "feat-a", None).expect("first worktree");
        assert!(
            wt1.starts_with(&group),
            "precondition: first worktree under repo.worktrees/, got {wt1:?}"
        );

        // Add a SECOND worktree, asking from INSIDE the first one.
        let wt2 = add(&wt1, "feat-b", None).expect("second worktree from inside the first");

        assert_eq!(
            wt2,
            group.join("feat-b"),
            "worktree must anchor on the main repo, got {wt2:?}"
        );
        assert!(
            !wt2.starts_with(&wt1),
            "worktree must NOT nest under the asking linked worktree: {wt2:?}"
        );
    }

    #[test]
    fn add_to_bare_repo_anchors_beside_repo_root() {
        // A bare main repo (no working tree) must still accept `add()`:
        // `git worktree add` supports it, but the gix path used to bail with
        // "cannot add a worktree to a bare repository" because a bare repo has
        // no `workdir()` — which broke `create_worktree` on spyc's own canonical
        // layout (a bare main checkout with sibling worktrees). The new worktree
        // must land beside the repo root (`<root>.worktrees/<branch>`), derived
        // from the `<root>/.git` git dir.
        let (_tmp, main) = init_repo();
        // Flip the repo bare so gix reports no workdir, exercising the
        // bare-fallback path. The `.git` dir and its objects stay in place.
        run_git(&main, &["config", "core.bare", "true"]);
        let base_head = gix_head_sha(&main); // a bare repo's HEAD still resolves

        let target = add(&main, "wt-bare", None).expect("add to bare repo must succeed");

        let group = main.parent().unwrap().join("repo.worktrees");
        assert_eq!(
            target,
            group.join("wt-bare"),
            "worktree must anchor beside the bare repo root, got {target:?}"
        );
        assert!(target.is_dir(), "worktree dir must be materialized");
        assert_eq!(
            gix_head_sha(&target),
            base_head,
            "new worktree HEAD must match the bare repo's base commit"
        );
    }

    #[test]
    fn add_new_branch_real_git_accepts_worktree() {
        let (_tmp, main) = init_repo();
        let main_head = gix_head_sha(&main);

        let target = add(&main, "feature", None).expect("add worktree");

        // The worktree's gitfile must point to an ABSOLUTE, existing admin
        // dir — a relative `gitdir:` (which git resolves against the
        // worktree, not the repo) is the failure mode we're guarding.
        let gf = std::fs::read_to_string(target.join(".git")).unwrap_or_default();
        let admin = gf.strip_prefix("gitdir:").map_or_default(str::trim);
        assert!(
            Path::new(admin).is_absolute() && Path::new(admin).is_dir(),
            "broken gitfile: {gf:?} (admin abs={}, exists={}); cwd={:?}",
            Path::new(admin).is_absolute(),
            Path::new(admin).is_dir(),
            std::env::current_dir(),
        );

        // Worktrees are grouped under `<repo>.worktrees/` (a sibling of the
        // repo), not bare in the repo's parent.
        assert_eq!(
            target
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("repo.worktrees"),
            "worktree should be grouped under <repo>.worktrees/, got {target:?}"
        );

        // (a) The target exists with the committed files checked out.
        assert!(target.is_dir(), "target dir missing: {}", target.display());
        assert_eq!(
            std::fs::read_to_string(target.join("f.txt")).unwrap(),
            "v1\nv2\n"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("sub").join("g.txt")).unwrap(),
            "g1\n"
        );

        // (b) Real git lists the new worktree with branch refs/heads/feature.
        let porcelain = run_git(&main, &["worktree", "list", "--porcelain"]);
        let target_canon = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
        assert!(
            porcelain
                .lines()
                .any(|l| l == format!("worktree {}", target_canon.display())
                    || l == format!("worktree {}", target.display())),
            "porcelain missing worktree line:\n{porcelain}"
        );
        assert!(
            porcelain.contains("branch refs/heads/feature"),
            "porcelain missing branch:\n{porcelain}"
        );

        // (c) the worktree is clean and (d) its HEAD matches main — via gix
        // in-process (reliable under the suite's CWD thrash; see
        // `gix_head_sha`). The gitfile→admin chain was asserted above, and (b)
        // already had real `git` accept + list the worktree.
        assert!(
            crate::git::status::repo_status(&target).is_some_and(|e| e.is_empty()),
            "worktree should be clean, got {:?}",
            crate::git::status::repo_status(&target)
        );
        assert_eq!(
            gix_head_sha(&target),
            main_head,
            "worktree HEAD != main HEAD"
        );

        // (e) The branch exists in the repo.
        let branches = run_git(&main, &["branch", "--list", "feature"]);
        assert!(branches.contains("feature"), "branch missing: {branches:?}");
    }

    #[test]
    fn add_existing_branch_checks_out_that_branch() {
        let (_tmp, main) = init_repo();
        // Pre-create a branch at an earlier commit so it's distinguishable.
        run_git(&main, &["branch", "existing", "HEAD~1"]);
        let existing_head = rev_parse(&main, "existing");
        assert_ne!(existing_head, rev_parse(&main, "HEAD"));

        let target = add(&main, "existing", None).expect("add worktree for existing branch");

        // It checks out the existing branch's commit, not a fresh HEAD branch
        // (gix in-process — see `gix_head_sha`).
        assert_eq!(
            gix_head_sha(&target),
            existing_head,
            "worktree should be on the existing branch's commit"
        );
        let porcelain = run_git(&main, &["worktree", "list", "--porcelain"]);
        assert!(porcelain.contains("branch refs/heads/existing"));
        // f.txt at HEAD~1 had only "v1\n".
        assert_eq!(
            std::fs::read_to_string(target.join("f.txt")).unwrap(),
            "v1\n"
        );
    }

    /// A worktree on a disk that doesn't answer is listed all the same
    /// (#2774): no linked worktree is opened, which would look at its folder,
    /// and what is said is what opening it says.
    #[test]
    fn list_opens_no_linked_worktree() {
        let (_tmp, repo) = init_repo();
        for args in [
            &["worktree", "add", "../far", "-b", "feat/far"][..],
            &["worktree", "add", "--detach", "../bare-commit"],
            &["worktree", "add", "../packed", "-b", "packed"],
            &["pack-refs", "--all"],
            &["worktree", "add", "../unborn", "-b", "unborn"],
        ] {
            run_git(&repo, args);
        }
        let unborn = repo.join("../unborn");
        run_git(&unborn, &["checkout", "-q", "--orphan", "new"]);
        let said = |all: Vec<super::Worktree>| -> Vec<(PathBuf, String, String)> {
            let said = all.into_iter().map(|w| (w.path, w.branch, w.head));
            said.collect()
        };
        for from in [&repo, &unborn] {
            let opened = std::cell::Cell::new(0);
            let read = super::list_opening(from, &|proxy| {
                opened.set(opened.get() + 1);
                super::opened_head(proxy)
            });
            assert_eq!(opened.get(), 0, "worktrees opened");
            let read = said(read.unwrap());
            assert_eq!(read.len(), 5);
            let main = gix::open(&repo).unwrap();
            for proxy in main.worktrees().unwrap() {
                let path = proxy.base().unwrap();
                let (head, branch) = super::opened_head(proxy).unwrap();
                assert!(
                    read.contains(&(path, branch.clone(), head)),
                    "{branch}: {read:?}"
                );
            }
        }
    }

    /// The branch `list` shows for the worktree in `far`, a linked one.
    fn far_branch(repo: &Path) -> String {
        let far = std::fs::canonicalize(repo.join("../far")).unwrap();
        let all = super::list(repo).unwrap();
        let is_far = |w: &super::Worktree| std::fs::canonicalize(&w.path).is_ok_and(|p| p == far);
        all.into_iter().find(is_far).unwrap().branch
    }

    /// A branch that points at another is that other one, to git too, whether
    /// or not it has a commit.
    #[test]
    fn list_names_the_branch_an_alias_points_at() {
        let (_tmp, repo) = init_repo();
        run_git(&repo, &["worktree", "add", "../far", "-b", "far"]);
        run_git(&repo, &["branch", "real/one"]);
        for (at, target) in [
            ("refs/heads/middle", "refs/heads/real/one"),
            ("refs/heads/alias", "refs/heads/middle"),
            ("refs/heads/early", "refs/heads/unborn"),
        ] {
            run_git(&repo, &["symbolic-ref", at, target]);
        }
        let far = repo.join("../far");
        for (head, branch) in [("alias", "real/one"), ("early", "unborn"), ("far", "far")] {
            run_git(
                &far,
                &["symbolic-ref", "HEAD", &format!("refs/heads/{head}")],
            );
            let porcelain = run_git(&repo, &["worktree", "list", "--porcelain"]);
            let line = format!("branch refs/heads/{branch}\n");
            assert!(porcelain.contains(&line), "premise: {porcelain}");
            assert_eq!(far_branch(&repo), branch);
        }
    }

    /// With reftable `HEAD` is a stub that names no branch, the same in every
    /// worktree. gix can't read the real one.
    #[test]
    fn list_never_shows_reftables_stub_as_a_branch() {
        let (_tmp, repo) = init_repo();
        run_git(&repo, &["worktree", "add", "../far", "-b", "far"]);
        let head = repo.join(".git/worktrees/far/HEAD");
        std::fs::write(head, "ref: refs/heads/.invalid\n").unwrap();
        assert_eq!(far_branch(&repo), "(detached)");
    }

    #[test]
    fn list_orders_main_first_then_linked() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");

        let worktrees = list(&main).expect("list");
        assert_eq!(worktrees.len(), 2, "expected main + linked");

        // Main worktree first.
        assert_eq!(worktrees[0].path, main);
        assert_eq!(worktrees[0].branch, "main");
        assert_eq!(worktrees[0].head.len(), 7);
        assert!(worktrees[0].head.chars().all(|c| c.is_ascii_hexdigit()));

        // Linked worktree second.
        assert_eq!(worktrees[1].path, target);
        assert_eq!(worktrees[1].branch, "feature");
        assert_eq!(worktrees[1].head.len(), 7);

        // Cross-check against real git porcelain: same order (main first).
        let porcelain = run_git(&main, &["worktree", "list", "--porcelain"]);
        let git_paths: Vec<&str> = porcelain
            .lines()
            .filter_map(|l| l.strip_prefix("worktree "))
            .collect();
        assert_eq!(git_paths.len(), 2, "git should list two worktrees");
        assert!(
            git_paths[0].ends_with("repo"),
            "git's first worktree should be main: {git_paths:?}"
        );
        assert!(
            git_paths[1].ends_with("feature"),
            "git's second worktree should be the linked one: {git_paths:?}"
        );
        // Our short head should match git's HEAD line truncated to 7.
        let git_heads: Vec<String> = porcelain
            .lines()
            .filter_map(|l| l.strip_prefix("HEAD "))
            .map(|h| h[..7].to_string())
            .collect();
        assert_eq!(worktrees[0].head, git_heads[0]);
        assert_eq!(worktrees[1].head, git_heads[1]);
    }

    #[test]
    fn list_from_linked_worktree_still_shows_main_first() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");

        // Listing from INSIDE the linked worktree must still enumerate the
        // main worktree + the linked one, main first — NOT list the current
        // linked worktree as `[1]` and drop main. The old code emitted
        // `repo.workdir()`, which for a repo opened from a linked worktree is
        // the linked dir, so the user couldn't switch back to main (Spencer:
        // "[1] shows where I currently am, can't switch back to my git home").
        let from_linked = list(&target).expect("list from linked worktree");
        let paths: Vec<_> = from_linked.iter().map(|w| w.path.clone()).collect();
        assert!(
            paths.contains(&main),
            "main worktree missing when listing from a linked worktree: {paths:?}"
        );
        assert_eq!(
            from_linked[0].path, main,
            "main worktree must be listed first regardless of which worktree we list from: {paths:?}"
        );
        assert_eq!(
            from_linked.len(),
            2,
            "expected exactly main + one linked worktree (no duplicate of the current one): {paths:?}"
        );
        // And the order/labels match listing from main itself.
        let from_main = list(&main).expect("list from main");
        let main_paths: Vec<_> = from_main.iter().map(|w| w.path.clone()).collect();
        assert_eq!(
            paths, main_paths,
            "listing must be identical whether opened from main or a linked worktree"
        );
    }

    #[test]
    fn only_the_main_worktree_is_flagged_primary() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");

        // From either vantage point exactly one entry — the main worktree — is
        // primary. The `W l` picker's "(main worktree)" marker rides this flag,
        // and it's the only thing naming the main checkout once a feature branch
        // is checked out there, so a linked worktree wearing it would send the
        // user to the wrong dir.
        for from in [&main, &target] {
            let listed = list(from).expect("list");
            let flagged: Vec<_> = listed
                .iter()
                .filter(|w| w.primary)
                .map(|w| w.path.clone())
                .collect();
            assert_eq!(
                flagged,
                vec![main.clone()],
                "listing from {from:?} should flag only the main worktree"
            );
        }
    }

    /// Entries in `dir` whose name marks a renamed-aside worktree.
    fn aside_copies(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains(".spyc-removing-"))
            .collect()
    }

    fn git_lists(main: &Path, name: &str) -> bool {
        run_git(main, &["worktree", "list", "--porcelain"]).contains(name)
    }

    /// #327: a delete that fails partway (macOS `ENOTEMPTY` from a process
    /// writing into `target/`) must strand bytes, never half a worktree. The
    /// tree is renamed aside and its admin dir removed before the delete runs,
    /// so git's view is already consistent when the delete fails, and the
    /// renamed copy is reported rather than left as a mystery.
    #[test]
    fn a_failing_delete_strands_bytes_not_a_worktree() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");
        let admin_dir = admin_of(&target);
        let enotempty = |_: &Path| {
            Err(std::io::Error::new(
                std::io::ErrorKind::DirectoryNotEmpty,
                "Directory not empty (os error 66)",
            ))
        };
        let removal = remove_inner_with(&target, false, &enotempty, &[0, 0])
            .expect("the removal itself succeeds");
        assert!(!target.exists(), "no half-worktree at the path");
        assert!(!admin_dir.exists(), "admin dir removed before the delete");
        assert!(!git_lists(&main, "feature"), "git no longer lists it");
        let [aside] = removal.leftovers.as_slice() else {
            panic!("the stranded copy is reported: {:?}", removal.leftovers);
        };
        assert!(aside.is_dir());
        assert_eq!(aside.parent(), target.parent(), "renamed in place, same fs");
    }

    /// The race #327 hit, with a real writer: a thread keeps creating files
    /// under `target/` by absolute path, as cargo and rust-analyzer do, while
    /// the worktree is removed. Whichever way the race falls, git's view ends
    /// consistent and the path never holds half a worktree.
    #[test]
    fn a_live_writer_never_leaves_half_a_worktree() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");
        let admin_dir = admin_of(&target);
        let deep = target.join("target/debug/incremental");
        std::fs::create_dir_all(&deep).unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let writer = {
            let stop = std::sync::Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut n = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    let dir = deep.join(format!("d{}", n % 64));
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(dir.join(format!("f{n}")), b"x");
                    n = n.wrapping_add(1);
                }
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(20));
        let removed = remove_force(&target);
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        removed.expect("the removal succeeds whatever the writer does");
        assert!(!admin_dir.exists(), "admin dir removed");
        assert!(!target.join(".git").exists(), "never half a worktree");
        assert!(!git_lists(&main, "feature"), "git no longer lists it");
    }

    /// A transient failure is retried, and a delete that gets there leaves
    /// nothing behind.
    #[test]
    fn a_transient_delete_failure_is_retried() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");
        let attempts = std::cell::Cell::new(0);
        let flaky = |p: &Path| {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 {
                Err(std::io::Error::new(
                    std::io::ErrorKind::DirectoryNotEmpty,
                    "Directory not empty (os error 66)",
                ))
            } else {
                std::fs::remove_dir_all(p)
            }
        };
        let removal = remove_inner_with(&target, false, &flaky, &[0]).expect("remove");
        assert_eq!(attempts.get(), 2);
        assert_eq!(removal.leftovers, [] as [std::path::PathBuf; 0]);
        assert_eq!(
            aside_copies(target.parent().unwrap()),
            [] as [std::path::PathBuf; 0]
        );
        assert!(!target.exists());
    }

    #[test]
    fn remove_clean_worktree_leaves_nothing() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");
        let admin_dir = admin_of(&target);
        assert!(admin_dir.is_dir(), "admin dir should exist before remove");

        remove(&target).expect("remove clean worktree");

        // The worktree dir and admin dir are both gone.
        assert!(!target.exists(), "worktree dir still present");
        assert!(!admin_dir.exists(), "admin dir not pruned");

        // Real git no longer lists it — WITHOUT needing a prune first.
        let porcelain = run_git(&main, &["worktree", "list", "--porcelain"]);
        assert!(
            !porcelain.contains("feature")
                && porcelain
                    .lines()
                    .filter(|l| l.starts_with("worktree "))
                    .count()
                    == 1,
            "git still lists the removed worktree:\n{porcelain}"
        );
    }

    #[test]
    fn remove_dirty_worktree_refuses() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");

        // Dirty a tracked file in the worktree.
        std::fs::write(target.join("f.txt"), "v1\nv2\nDIRTY\n").unwrap();

        let err = remove(&target).expect_err("dirty worktree should refuse removal");
        assert!(
            err.to_string().contains("modified or untracked"),
            "unexpected error: {err}"
        );
        // The worktree dir is still there.
        assert!(target.is_dir(), "dirty worktree was deleted!");
    }

    /// A look that stops at a file it can't open has told nothing of the rest.
    #[test]
    fn remove_refuses_a_worktree_it_cant_look_all_through() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");
        let file = target.join("f.txt");
        // As long as it was, so that git has to read it to tell.
        let len = std::fs::read(&file).unwrap().len();
        std::fs::write(&file, "x".repeat(len)).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if crate::git::test_support::opens_anything(&target) {
            return;
        }

        let why = remove(&target).expect_err("it can't be read").to_string();
        assert!(why.contains("f.txt"), "{why}");
        assert!(file.exists(), "the worktree was deleted");
    }

    #[test]
    fn remove_dirty_with_untracked_refuses() {
        let (_tmp, main) = init_repo();
        let target = add(&main, "feature", None).expect("add");
        std::fs::write(target.join("brand_new.txt"), "untracked\n").unwrap();

        let err = remove(&target).expect_err("untracked content should refuse removal");
        assert!(err.to_string().contains("modified or untracked"));
        assert!(target.is_dir());
    }

    #[test]
    fn list_works_from_a_repo_subdirectory() {
        let (_tmp, main) = init_repo();
        // `init_repo` creates `<main>/sub/` with a committed file.
        let sub = main.join("sub");
        assert!(sub.is_dir(), "fixture should have a subdir");

        // `W l` passes the user's listing dir; browsing `repo/sub/` must still
        // find the repo (upward discovery), not fail "not a git repository"
        // the way the strict `gix::open(dir)` did.
        let from_sub = list(&sub).expect("list from a repo subdirectory");
        assert_eq!(
            from_sub[0].path,
            main,
            "subdir list should resolve the enclosing repo, main first: {:?}",
            from_sub.iter().map(|w| &w.path).collect::<Vec<_>>()
        );
    }

    #[test]
    fn add_works_from_a_repo_subdirectory() {
        let (_tmp, main) = init_repo();
        let sub = main.join("sub");

        // Adding from a subdir must anchor the worktree on the REPO root
        // (`<repo>.worktrees/<branch>`), not on the subdir.
        let target = add(&sub, "feature", None).expect("add from a repo subdirectory");
        assert_eq!(
            target
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("repo.worktrees"),
            "worktree should be grouped under the repo's <repo>.worktrees/, got {target:?}"
        );
        assert!(
            target.is_dir(),
            "worktree dir missing: {}",
            target.display()
        );
        // Real git accepts it against the MAIN repo.
        let porcelain = run_git(&main, &["worktree", "list", "--porcelain"]);
        assert!(
            porcelain.contains("branch refs/heads/feature"),
            "porcelain missing the new worktree:\n{porcelain}"
        );
    }

    #[test]
    fn list_none_outside_repo() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(list(tmp.path()).is_none());
    }

    #[test]
    fn lock_claims_a_worktree_and_remove_refuses_until_released() {
        let (_tmp, main) = init_repo();
        let wt = add(&main, "feature", None).expect("add worktree");
        assert_eq!(lock_reason(&wt), None, "fresh worktree is unlocked");

        // Claim it; the reason round-trips and remove refuses, surfacing it.
        lock(&wt, "agent A: working").expect("lock");
        assert_eq!(lock_reason(&wt).as_deref(), Some("agent A: working"));
        let err = remove(&wt).expect_err("remove must refuse a locked worktree");
        assert!(
            err.to_string().contains("agent A: working"),
            "lock reason should be in the refusal: {err}"
        );

        // Release, then a clean remove proceeds.
        unlock(&wt).expect("unlock");
        assert_eq!(lock_reason(&wt), None);
        remove(&wt).expect("remove after release");
        assert!(!wt.exists());
    }

    #[test]
    fn materialize_worktree_cleans_up_partial_dirs_on_failure() {
        // The cleanup-on-failure fix: when checkout fails partway, both the
        // target and admin directories `materialize_worktree` created must be
        // removed so a retry with the same branch name isn't blocked by the
        // non-empty-dir guard. Force a deterministic failure by passing a null
        // ObjectId as the tree id — `index_from_tree` can't resolve it, so
        // checkout_and_write errors *after* the directories are created.
        let (_tmp, main) = init_repo();
        let group = main.parent().unwrap().join("repo.worktrees");
        let target = group.join("boom");
        let admin_dir = main.join(".git").join("worktrees").join("boom");
        assert!(
            !target.exists() && !admin_dir.exists(),
            "clean precondition"
        );

        let repo = gix::open(&main).expect("open repo");
        let bogus_tree = gix::ObjectId::null(repo.object_hash());

        let res = super::materialize_worktree(repo, bogus_tree, &target, &admin_dir, "boom");
        assert!(res.is_err(), "null tree id must fail the checkout");

        // Both directories the helper created must be gone — without the
        // cleanup, the empty `target` would block a same-name retry.
        assert!(!target.exists(), "partial target dir not cleaned up");
        assert!(!admin_dir.exists(), "partial admin dir not cleaned up");
    }

    /// A prune between the admin dir's creation and its `gitdir` file, which
    /// `add` writes last, used to delete the dir and the emptied `worktrees/`
    /// with it, failing the index write with "nearest existing ancestor:
    /// .git". `git commit` runs that prune in the background (its detached
    /// `maintenance run --auto` includes `worktree-prune`), so it raced the
    /// worktree tests on slow CI, and can race a real `add` the same way.
    #[test]
    fn a_prune_during_add_leaves_the_worktree_being_built() {
        let (_tmp, main) = init_repo();
        let target = main
            .parent()
            .unwrap()
            .join("repo.worktrees")
            .join("feature");
        let admin_dir = main.join(".git").join("worktrees").join("feature");
        let repo = gix::open(&main).expect("open repo");
        let tree = repo
            .head_commit()
            .expect("head commit")
            .tree_id()
            .expect("tree id")
            .detach();

        super::materialize_worktree_with(repo, tree, &target, &admin_dir, "feature", &|| {
            run_git(&main, &["worktree", "prune"]);
        })
        .expect("a prune mid-add must leave the worktree being built");

        assert!(admin_dir.join("gitdir").is_file());
        assert!(
            !admin_dir.join("locked").exists(),
            "the lock is released once the worktree is built"
        );
    }

    #[test]
    fn add_succeeds_after_a_prior_failed_attempt() {
        // End-to-end companion: a failed materialize leaves nothing behind, so
        // a subsequent real `add` with the SAME branch name succeeds (the bug
        // was that leftover dirs tripped the "already exists and not empty"
        // guard forever).
        let (_tmp, main) = init_repo();
        let group = main.parent().unwrap().join("repo.worktrees");
        let target = group.join("feature");
        let admin_dir = main.join(".git").join("worktrees").join("feature");

        let repo = gix::open(&main).expect("open repo");
        let bogus_tree = gix::ObjectId::null(repo.object_hash());
        assert!(
            super::materialize_worktree(repo, bogus_tree, &target, &admin_dir, "feature").is_err(),
            "forced failure"
        );

        // Same branch name now adds cleanly.
        let added = add(&main, "feature", None).expect("retry add after failure");
        assert_eq!(added, target);
        assert!(added.is_dir());
    }

    #[test]
    fn write_index_gives_up_on_a_stuck_lock_instead_of_hanging() {
        // A permanently-held `index.lock` must make the write FAIL (surfacing
        // the lock error) after the bounded retries — never hang, never skip
        // the write. The complementary recover-from-a-TRANSIENT-lock path is
        // covered by add_succeeds_after_a_prior_failed_attempt, which now runs
        // through the same retry helper.
        let (_tmp, main) = init_repo();
        let repo = gix::open(&main).expect("open repo");
        let tree = repo
            .head_commit()
            .expect("head commit")
            .tree_id()
            .expect("tree id")
            .detach();
        let mut index = repo.index_from_tree(&tree).expect("index from tree");

        let index_path = main.join(".git").join("wtidx-stuck-lock-test");
        index.set_path(&index_path);
        // Plant the lock gix acquires (`<resource>.lock`) so every attempt
        // fails immediately.
        let lock_path = index_path.with_extension("lock");
        std::fs::write(&lock_path, b"").expect("plant stuck lock");

        let err = super::write_index_with_lock_retry(&mut index)
            .expect_err("a permanently-held lock must surface an error");
        assert!(
            err.to_string().contains("lock"),
            "error should name the lock, got: {err}"
        );
        // A held lock is contention, so it must consume the whole retry budget
        // rather than fail on the first attempt — the classifier added alongside
        // this fails fast on deterministic faults, and must not catch this one.
        assert!(
            err.to_string().contains("10 attempts"),
            "contention should exhaust the retries, got: {err}"
        );
        // The write never landed while the lock was held.
        assert!(
            !index_path.exists(),
            "index must not be written out under a held lock"
        );
        // Contention is not a missing-directory fault, so the parent note stays
        // out of the message — it would be noise on the common failure.
        assert!(
            !err.to_string().contains("nearest existing ancestor"),
            "a held lock must not be reported as a directory problem: {err}"
        );
    }

    /// A write whose target directory is MISSING must say so.
    ///
    /// This reproduces the CI failure's shape deliberately: the outer error is
    /// `Could not acquire lock`, but nothing holds the lock — the parent is gone.
    /// Three rounds of retry-widening were spent while that read as contention, so
    /// the message now has to distinguish them, and it has to name the nearest
    /// ancestor that does exist (a missing grandparent implicates a different
    /// culprit than a missing admin dir).
    #[test]
    fn a_missing_parent_directory_is_reported_as_such_not_as_contention() {
        let (_tmp, main) = init_repo();
        let repo = gix::open(&main).expect("open repo");
        let tree = repo
            .head_commit()
            .expect("head commit")
            .tree_id()
            .expect("tree id")
            .detach();
        let mut index = repo.index_from_tree(&tree).expect("index from tree");

        // Two levels of missing directory, so the "nearest existing ancestor"
        // report has something non-trivial to find.
        let missing = main.join(".git").join("gone").join("deeper");
        index.set_path(missing.join("index"));

        let err = super::write_index_with_lock_retry(&mut index)
            .expect_err("writing into a missing directory must fail");
        let msg = err.to_string();
        // Failed fast — this is deterministic, not contention.
        assert!(
            msg.contains("1 attempt)"),
            "a missing directory must not burn the retry budget: {msg}"
        );
        assert!(
            msg.contains("nearest existing ancestor"),
            "must report the directory state, not just the lock error: {msg}"
        );
        assert!(
            msg.contains(".git"),
            "the nearest existing ancestor should be named: {msg}"
        );
    }

    #[test]
    #[expect(
        clippy::default_trait_access,
        reason = "gix::fs, the one path to SharedPermissions, is behind gix's unstable feature"
    )]
    fn only_genuine_contention_is_retried() {
        use gix::error::{ErrorExt, ResultExt, message};
        use std::io::{Error as IoErr, ErrorKind};

        // What `index.write` returns when it can't take the lock at `index`.
        let acquire = |index: &Path| {
            gix::lock::File::acquire(
                index,
                gix::lock::acquire::Fail::Immediately,
                None,
                Default::default(),
                None,
            )
            .or_raise(|| message("Could not acquire lock for index file"))
            .map(drop)
            .expect_err("the lock can't be taken")
        };
        let dir = tempfile::tempdir().expect("tempdir");

        // Someone holds index.lock — the case the backoff exists for.
        std::fs::write(dir.path().join("index.lock"), b"").expect("plant the lock");
        assert!(
            super::lock_contention_is_transient(&acquire(&dir.path().join("index"))),
            "a held lock is the retryable case"
        );

        // Nobody holds the lock: its parent is missing, and waiting won't create it.
        assert!(
            !super::lock_contention_is_transient(&acquire(&dir.path().join("gone/index"))),
            "a missing parent directory must fail fast"
        );

        // Momentary unavailability — a contender created the lock file just now.
        for kind in [
            ErrorKind::AlreadyExists,
            ErrorKind::WouldBlock,
            ErrorKind::Interrupted,
        ] {
            let e = IoErr::new(kind, "momentary")
                .and_raise(message("Could not acquire lock for index file"));
            assert!(
                super::lock_contention_is_transient(&e),
                "{kind:?} describes momentary unavailability and should retry"
            );
        }

        // Deterministic faults. Retrying these burns the whole backoff budget
        // and then reports the fault as lock contention, which is what made the
        // CI failure undiagnosable for three rounds.
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::NotFound,
            ErrorKind::Other,
        ] {
            let e = IoErr::new(kind, "deterministic")
                .and_raise(message("Could not acquire lock for index file"));
            assert!(
                !super::lock_contention_is_transient(&e),
                "{kind:?} cannot be fixed by waiting and must fail fast"
            );
        }

        // A failure that isn't about the lock at all is never contention.
        let serialize = IoErr::new(ErrorKind::BrokenPipe, "write out")
            .and_raise(message("Could not write index"));
        assert!(
            !super::lock_contention_is_transient(&serialize),
            "a serialization failure is not lock contention"
        );
    }

    #[test]
    fn error_chain_names_the_cause_an_opaque_wrapper_hides() {
        use gix::error::{ErrorExt, message};
        // The outer message names neither the cause nor the path, so reporting
        // it alone says only "could not acquire lock" no matter why. The chain
        // has to carry the real cause.
        let e = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied by fs")
            .and_raise(message("Could not acquire lock for index file"));
        let rendered = crate::git::error_chain(&e);
        assert!(
            rendered.contains("Could not acquire lock"),
            "keeps the outer message: {rendered}"
        );
        assert!(
            rendered.contains("denied by fs"),
            "must surface the underlying cause: {rendered}"
        );
    }

    #[test]
    fn worktree_mutations_are_serialized_under_test() {
        // The cfg(test) mutex must give strict mutual exclusion so parallel
        // worktree tests never overlap their gix lock lifecycles — the concurrency
        // that produced the CI "could not acquire lock for index file" flake.
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let inside = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let inside = Arc::clone(&inside);
                let max_seen = Arc::clone(&max_seen);
                std::thread::spawn(move || {
                    let _serial = super::serialize_worktree_mutation();
                    let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                    max_seen.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for h in handles {
            h.join().expect("serialized worker joins");
        }
        assert_eq!(
            max_seen.load(Ordering::SeqCst),
            1,
            "at most one worktree mutation may hold the serialization lock at a time"
        );
    }
}
