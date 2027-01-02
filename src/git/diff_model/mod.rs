//! Structured diff/show model builders on gix (no `git` subprocess).
//!
//! These produce a pure-data [`DiffModel`](crate::git::model) /
//! [`CommitMeta`](crate::git::model::CommitMeta) straight from gix and feed
//! the in-house renderer in [`crate::ui::diff_render`]. They are the live
//! diff/show path — production no longer shells out to git.
//!
//! Five scopes mirror spyc's git keys:
//! * [`diff_head_to_worktree`] — `gd`: `HEAD` vs the working tree
//!   (staged + unstaged + untracked).
//! * [`diff_since_base`] — `gm` / `:diff`: the commit a branch left its base
//!   at vs the working tree, so the branch's commits and its uncommitted work.
//! * [`diff_cached`] — `gD`: `HEAD` tree vs the index (staged only).
//! * [`diff_index_to_worktree`] — `gu`: the index vs the working tree
//!   (unstaged only — plain `git diff`, "what changed since you staged").
//! * [`show_model`] — `git show <rev>`: a commit vs its first parent
//!   (root commit → vs the empty tree), plus commit metadata.
//!
//! The line-level hunks come from gix's blob diff (see [`blob`]): each changed
//! file's old + new blob are set as resources on a `gix::diff::blob::Platform`,
//! then `prepare_diff()` either flags the pair binary or yields an
//! `InternedInput` we run through `imara-diff` and reassemble into git-style
//! hunks with `CONTEXT_LINES` of context. Per-change → `FileDiff` translation
//! lives in [`build`]. A submodule is compared by its commit, the working
//! tree's being the one checked out in it.
//!
//! `app/git_view_session.rs` builds these models off-thread and renders
//! them in-house.

mod blob;
mod build;
mod committed;

pub use blob::{beyond_a_link, commit_meta, format_git_time, path_selected};

use crate::git::branch::ForkPoint;
use crate::git::discovery::{head_commit, head_tree, open, tree_of};
use crate::git::model::DiffModel;
use crate::git::reach::Opened;
use crate::git::walk;
use anyhow::Context;
use std::collections::BTreeSet;
use std::path::Path;

/// Decoded-object LRU budget for the `gd` per-path HEAD-tree lookups. Tree
/// objects are small (sub-KB), so a few MB caches every directory a realistic
/// diff touches — shared parent trees get decoded once instead of once per
/// changed file. Bounded LRU, lives only for the off-thread model build.
const OBJECT_CACHE_BYTES: usize = 8 * 1024 * 1024;

use blob::{MAX_DIFF_LINES, Sides, account_file, tree_blob_at};
use build::{
    OwnedIndexChange, WorkItem, build_index_change_file, build_index_submodule,
    build_tree_change_file, build_worktree_path, build_worktree_rename,
    collect_index_worktree_plan, collect_worktree_plan, is_in_conflict, own_index_change,
    staged_at, submodules_in_conflict, unchanged_from_old, with_conflicts,
};
use committed::{committed_paths, fold_committed, of_a_folder};

/// The diff machinery of `repo`, whose "new" side a null id reads from the
/// working tree at `workdir`, tracked or not.
fn sides_with_worktree(repo: &Opened, workdir: &Path) -> anyhow::Result<Sides> {
    use gix::diff::blob::pipeline::{Mode, WorktreeRoots};
    let roots = WorktreeRoots {
        old_root: None,
        new_root: Some(workdir.to_path_buf()),
    };
    let cache = repo.diff_resource_cache(Mode::ToGit, roots);
    Ok(cache.context("setting up the diff")?.into())
}

/// The diff machinery of `repo` where both sides are its objects.
fn sides_of_trees(repo: &gix::Repository) -> anyhow::Result<Sides> {
    let cache = repo.diff_resource_cache_for_tree_diff();
    Ok(cache.context("setting up the diff")?.into())
}

/// `gd` scope: working tree (staged + unstaged) vs `HEAD`. For every changed
/// tracked path the old side is the `HEAD`-tree blob and the new side is the
/// worktree file; untracked files come back as all-addition `FileDiff`s
/// (replacing the old `git diff --no-index /dev/null` trick). Before the first
/// commit every file is one. A repository that can't be read whole is an error,
/// in this scope as in each other: the parts that could be would pass for all
/// that changed.
///
/// `paths` (repo-relative, forward-slash) optionally restricts the result to
/// matching files/subtrees; empty means "everything".
pub fn diff_head_to_worktree(repo_root: &Path, paths: &[String]) -> anyhow::Result<DiffModel> {
    head_to_worktree(&mut Opened::own(repo_root)?, paths)
}

/// [`diff_head_to_worktree`] of a repository already open.
pub fn head_to_worktree(repo: &mut Opened, paths: &[String]) -> anyhow::Result<DiffModel> {
    // Cache decoded objects so the per-changed-path old-tree lookups in
    // `diff_tree_to_worktree` (`tree_blob_at` → root-down
    // `lookup_entry_by_path`)
    // reuse shared parent trees instead of re-decoding them from the pack for
    // every path. Without it a large diff over a deep tree pays O(N·depth) tree
    // decodes, re-walking the same directories once per changed file. Adaptive
    // LRU (only caches trees actually touched); `_if_unset` respects a
    // user-configured `core.deltaBaseCacheLimit`-style size if one is already
    // set.
    repo.cache_objects(OBJECT_CACHE_BYTES);
    let head = head_tree(repo)?;
    diff_tree_to_worktree(repo, head.as_ref(), BTreeSet::new(), paths)
}

/// A branch's changes since it left its base, and where it left it.
pub struct BranchDiff {
    /// Where `HEAD` left the base.
    pub fork: ForkPoint,
    /// The fork's tree vs the working tree.
    pub model: DiffModel,
}

/// `gm` / `:diff` scope: the working tree (staged + unstaged + untracked) vs
/// the commit `HEAD` left `base` at ([`crate::git::branch::fork_point`]), so
/// `git diff $(git merge-base <base> HEAD)` plus untracked files. Its paths
/// are those the branch's commits changed since the fork and those `gd` shows;
/// each one's old side is the fork's blob. A rename committed on the branch
/// shows as a deletion and an addition; a staged one pairs as `gd` pairs it.
/// A path the working tree has put back as it was at the fork is left out, as
/// `git diff` leaves it out. `paths` restricts the result as in
/// [`diff_head_to_worktree`].
pub fn diff_since_base(
    repo_root: &Path,
    base: Option<&str>,
    paths: &[String],
) -> anyhow::Result<BranchDiff> {
    since_base(&mut Opened::own(repo_root)?, base, paths)
}

/// [`diff_since_base`] of a repository already open.
pub fn since_base(
    repo: &mut Opened,
    base: Option<&str>,
    paths: &[String],
) -> anyhow::Result<BranchDiff> {
    repo.cache_objects(OBJECT_CACHE_BYTES);
    let fork = crate::git::branch::fork_point(repo, base)?;
    let fork_commit = (repo.find_commit(fork.commit))
        .with_context(|| format!("reading the fork commit {}", fork.commit))?;
    let fork_tree = tree_of(&fork_commit).context("reading the fork commit")?;
    let head = head_tree(repo)?.context("HEAD has no commit yet")?;
    let committed = committed_paths(repo, &fork_tree, &head)
        .context("listing the branch's committed changes")?;
    let model = diff_tree_to_worktree(repo, Some(&fork_tree), committed, paths)?;
    Ok(BranchDiff { fork, model })
}

/// The working tree vs `old_tree` (`None`: an unborn `HEAD`, so everything is
/// an addition) over the status walk's plan and `committed`, the paths commits
/// since `old_tree` changed. `gd` is the case where `old_tree` is `HEAD`'s and
/// `committed` is empty.
fn diff_tree_to_worktree(
    repo: &Opened,
    old_tree: Option<&gix::Tree<'_>>,
    committed: BTreeSet<String>,
    paths: &[String],
) -> anyhow::Result<DiffModel> {
    let workdir = repo.workdir().context(NO_WORKING_TREE)?;
    // Which paths are submodules: a directory alone doesn't say.
    let index = walk::index(repo)?;
    let conflicts = submodules_in_conflict(&index, paths);
    let mut rc = sides_with_worktree(repo, workdir)?;

    // Reduce the status walk to a per-path plan of what to diff against the
    // worktree, with rename pairs detected and untracked files individual.
    let mut plan = walk::whole(repo, || collect_worktree_plan(repo))?;
    if !committed.is_empty() {
        plan = fold_committed(plan, committed, old_tree)?;
    }
    plan.retain(|w| {
        w.selected(paths) && !is_in_conflict(&conflicts, w.key()) && !w.kept_back(repo)
    });
    plan.sort_by(|a, b| a.key().cmp(b.key()));

    let mut budget = MAX_DIFF_LINES;
    let mut files = Vec::new();
    let mut truncated = false;

    for item in plan {
        if truncated {
            break;
        }
        let file = match item {
            WorkItem::Rename {
                source, dest, copy, ..
            } => {
                let old = tree_blob_at(old_tree, &source)?;
                build_worktree_rename(&mut rc, repo, old, &source, &dest, copy)
            }
            WorkItem::Path { path } => {
                let old = tree_blob_at(old_tree, &path)?;
                build_worktree_path(&mut rc, repo, &path, old, staged_at(&index, &path))
                    .filter(|file| !unchanged_from_old(repo, &workdir.join(&path), old, file))
            }
        };
        if let Some(file) = file {
            account_file(&file, &mut budget, &mut truncated);
            files.push(file);
        }
    }

    Ok(DiffModel {
        files: with_conflicts(files, conflicts),
        truncated,
    })
}

/// Why a scope that reads the working tree has none of a bare repository.
const NO_WORKING_TREE: &str = "the repository has no working tree";

/// `gD` scope: `HEAD` tree vs the index (the "what would be committed" /
/// staged view).
///
/// Uses `tree_index_status` (HEAD tree diffed against the current worktree
/// index) with git's default rename detection (50%), then runs a blob diff
/// per change. `paths` restricts the result as in [`diff_head_to_worktree`].
pub fn diff_cached(repo_root: &Path, paths: &[String]) -> anyhow::Result<DiffModel> {
    head_to_index(&Opened::own(repo_root)?, paths)
}

/// [`diff_cached`] of a repository already open.
pub fn head_to_index(repo: &Opened, paths: &[String]) -> anyhow::Result<DiffModel> {
    // The empty tree on an unborn HEAD → everything staged is an addition.
    let head_tree_id = head_tree(repo)?.map_or_else(|| repo.empty_tree().id, |tree| tree.id);
    let index = walk::index(repo)?;

    let conflicts = submodules_in_conflict(&index, paths);

    // gix's own default takes only what is below the process's directory, which
    // is the browsed folder.
    let mut whole = repo
        .pathspec(
            false,
            None::<&str>,
            false,
            &index,
            gix::worktree::stack::state::attributes::Source::IdMapping,
        )
        .context("setting up the diff")?;

    // Collect owned changes first so the diff resource cache (also borrowing
    // the repo's object store) isn't borrowed at the same time.
    let mut owned: Vec<OwnedIndexChange> = Vec::new();
    repo.tree_index_status(
        &head_tree_id,
        &index,
        Some(&mut whole),
        gix::status::tree_index::TrackRenames::Given(gix::diff::Rewrites::default()),
        |change, _tree_index, _worktree_index| -> gix::error::Result<gix::diff::index::Action> {
            if let Some(oc) = own_index_change(&change) {
                owned.push(oc);
            }
            Ok(std::ops::ControlFlow::Continue(()))
        },
    )
    .context("comparing the index with HEAD")?;

    let mut rc = sides_of_trees(repo)?;
    let mut budget = MAX_DIFF_LINES;
    let mut files = Vec::new();
    let mut truncated = false;

    owned.sort_by(|a, b| a.path().cmp(b.path()));
    for oc in owned {
        if truncated {
            break;
        }
        // One in conflict reads here as a submodule removed.
        if !oc.selected(paths)
            || is_in_conflict(&conflicts, oc.path())
            || repo.keeps_back(oc.path())
        {
            continue;
        }
        let file = build_index_submodule(&oc)
            .unwrap_or_else(|| build_index_change_file(&mut rc, repo, &oc));
        account_file(&file, &mut budget, &mut truncated);
        files.push(file);
    }

    Ok(DiffModel {
        files: with_conflicts(files, conflicts),
        truncated,
    })
}

/// `gu` scope: the index vs the working tree — plain `git diff` (the *unstaged*
/// changes). For every tracked path whose worktree content differs from the
/// **staged** (index) content the old side is the index blob and the new side
/// is the worktree file; untracked files come back as all-addition `FileDiff`s
/// (matching [`diff_head_to_worktree`]'s treatment, friendlier than git's
/// "show nothing for untracked").
///
/// This is "what changed since you staged": a file that is staged but not
/// further modified shows **nothing** (its worktree matches the index, so it
/// never enters the index↔worktree plan), and a file staged *and then* edited
/// shows only the post-stage delta — the gap [`diff_cached`] (staged vs `HEAD`)
/// and [`diff_head_to_worktree`] (everything vs `HEAD`) leave open.
///
/// `paths` restricts the result as in [`diff_head_to_worktree`].
pub fn diff_index_to_worktree(repo_root: &Path, paths: &[String]) -> anyhow::Result<DiffModel> {
    index_to_worktree(&mut Opened::own(repo_root)?, paths)
}

/// [`diff_index_to_worktree`] of a repository already open.
pub fn index_to_worktree(repo: &mut Opened, paths: &[String]) -> anyhow::Result<DiffModel> {
    // Same rationale as `diff_head_to_worktree`: cache decoded objects so the
    // per-path index-blob reads below reuse shared parent objects.
    repo.cache_objects(OBJECT_CACHE_BYTES);
    let repo = &*repo;
    let workdir = repo.workdir().context(NO_WORKING_TREE)?;
    // The status walk reads HEAD's tree too, and doesn't name what it can't.
    head_tree(repo)?;
    // The index supplies the OLD (staged) side for each changed path; loaded
    // once and indexed by path inside the loop.
    let index = walk::index(repo)?;
    let conflicts = submodules_in_conflict(&index, paths);
    let mut rc = sides_with_worktree(repo, workdir)?;

    // Plan: only the unstaged (index↔worktree) half of the status walk.
    let mut plan = walk::whole(repo, || collect_index_worktree_plan(repo))?;
    plan.retain(|p| {
        path_selected(p, paths) && !is_in_conflict(&conflicts, p) && !repo.keeps_back(p)
    });
    plan.sort();

    let mut budget = MAX_DIFF_LINES;
    let mut files = Vec::new();
    let mut truncated = false;

    for path in plan {
        if truncated {
            break;
        }
        // Old side = the index entry's staged blob (None ⇒ untracked addition).
        let staged = staged_at(&index, &path);
        if let Some(file) = build_worktree_path(&mut rc, repo, &path, staged, staged) {
            account_file(&file, &mut budget, &mut truncated);
            files.push(file);
        }
    }

    Ok(DiffModel {
        files: with_conflicts(files, conflicts),
        truncated,
    })
}

/// The tree of `commit`'s first parent. `None` for a root commit, as one at the
/// edge of a shallow clone is to git: its parents were never fetched.
fn parent_tree<'repo>(
    repo: &'repo gix::Repository,
    commit: &gix::Commit<'repo>,
) -> anyhow::Result<Option<gix::Tree<'repo>>> {
    let Some(parent) = commit.parent_ids().next().map(gix::Id::detach) else {
        return Ok(None);
    };
    let edge = (repo.shallow_commits()).context("reading where the shallow clone ends")?;
    if edge.is_some_and(|edge| edge.contains(&commit.id)) {
        return Ok(None);
    }
    let of = || format!("reading {parent}, the parent of {}", commit.id);
    let parent = repo.find_commit(parent).with_context(of)?;
    tree_of(&parent).with_context(of).map(Some)
}

/// `git show <rev>`: resolve `rev` to a commit, diff its tree against its
/// first-parent tree (root commit → vs the empty tree, so every line is an
/// addition), and return the commit metadata alongside the structured diff.
pub fn show_model(
    repo_root: &Path,
    rev: &str,
) -> anyhow::Result<(crate::git::model::CommitMeta, DiffModel)> {
    use gix::bstr::BStr;

    let repo = open(repo_root)?;
    let commit = if rev == "HEAD" {
        head_commit(&repo)?.context("HEAD has no commit yet")?
    } else {
        let bad = || format!("bad revision {rev}");
        let id = (repo.rev_parse_single(BStr::new(rev.as_bytes()))).with_context(bad)?;
        repo.find_commit(id).with_context(bad)?
    };
    let meta = commit_meta(&commit)?;

    let new_tree = tree_of(&commit)?;
    let parent_tree = parent_tree(&repo, &commit)?;

    let opts = gix::diff::Options::default().with_rewrites(Some(gix::diff::Rewrites::default()));
    let changes = repo
        .diff_tree_to_tree(parent_tree.as_ref(), Some(&new_tree), opts)
        .with_context(|| format!("comparing {} with its parent", commit.id))?;

    let mut rc = sides_of_trees(&repo)?;
    let mut budget = MAX_DIFF_LINES;
    let mut files = Vec::new();
    let mut truncated = false;

    // `show` has no path filter — every change in the commit is included.
    for change in changes.iter().filter(|change| !of_a_folder(change)) {
        if truncated {
            break;
        }
        let file = build_tree_change_file(&mut rc, &repo, change);
        account_file(&file, &mut budget, &mut truncated);
        files.push(file);
    }

    Ok((meta, DiffModel { files, truncated }))
}

#[cfg(test)]
mod tests {
    //! Structural / parity tests for the gix model builders. The production
    //! builders are pure in-process gix; `git` is a test-only fixture used to
    //! *construct* the repos and cross-check ids.
    use super::{
        diff_cached, diff_head_to_worktree, diff_index_to_worktree, diff_since_base, show_model,
    };
    use crate::fork_lock::Fork;
    use crate::git::model::{DiffKind, DiffModel, FileStatus, LineOrigin};
    use crate::git::test_support::run_git;
    use std::path::{Path, PathBuf};

    /// Fresh repo on `main`, canonicalized (macOS /var→/private/var so gix's
    /// absolute paths line up). No commits — callers add their own.
    fn empty_repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        (tmp, root)
    }

    /// `empty_repo` plus a committed `f.txt` of five numbered lines, so HEAD
    /// exists and there's a multi-line file to modify with surrounding context.
    fn repo_with_commit() -> (tempfile::TempDir, PathBuf) {
        let (tmp, root) = empty_repo();
        std::fs::write(root.join("f.txt"), "a\nb\nc\nd\ne\n").unwrap();
        run_git(&root, &["add", "f.txt"]);
        run_git(&root, &["commit", "-q", "-m", "c1"]);
        (tmp, root)
    }

    /// A link shows its target's name, as `git diff` has it, and never the lines
    /// of the file it leads to; one in a directory's place leaves what was in
    /// that directory deleted.
    #[test]
    fn a_diff_follows_no_link() {
        use std::os::unix::fs::symlink;
        let (_tmp, root) = empty_repo();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("key"), "secret\n").unwrap();
        std::fs::create_dir(root.join("conf")).unwrap();
        std::fs::write(root.join("conf/key"), "ours\n").unwrap();
        std::fs::write(root.join("was"), "text\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "c1"]);
        std::fs::remove_dir_all(root.join("conf")).unwrap();
        std::fs::remove_file(root.join("was")).unwrap();
        symlink(outside.path(), root.join("conf")).unwrap();
        for link in ["new", "was"] {
            symlink(outside.path().join("key"), root.join(link)).unwrap();
        }
        symlink("nowhere", root.join("dangling")).unwrap();

        let target = outside.path().join("key").display().to_string();
        for model in [
            diff_head_to_worktree(&root, &[]).unwrap(),
            diff_index_to_worktree(&root, &[]).unwrap(),
        ] {
            let added = |path: &str| {
                let lines = text_hunks(&model, path).iter().flat_map(|h| &h.lines);
                let added = lines.filter(|l| l.origin == LineOrigin::Add);
                added.map(|l| l.text.clone()).collect::<Vec<_>>()
            };
            assert_eq!(added("new"), [target.as_str()]);
            assert_eq!(added("was"), [target.as_str()]);
            assert_eq!(added("dangling"), ["nowhere"]);
            assert_eq!(added("conf/key"), [""; 0]);
            assert!(!format!("{model:?}").contains("secret"), "{model:?}");
        }
    }

    /// Pull the single text file matching `path` out of a model, asserting it's
    /// present and textual; returns its hunks.
    fn text_hunks<'a>(
        model: &'a crate::git::model::DiffModel,
        path: &str,
    ) -> &'a [crate::git::model::Hunk] {
        let file = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path) || f.old_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("no FileDiff for {path}: {:?}", model.files));
        match &file.kind {
            DiffKind::Text(h) => h,
            other => panic!("expected text diff for {path}, got {other:?}"),
        }
    }

    /// Collect the texts of lines of a given origin across all hunks.
    fn origin_texts(hunks: &[crate::git::model::Hunk], origin: LineOrigin) -> Vec<&str> {
        hunks
            .iter()
            .flat_map(|h| &h.lines)
            .filter(|l| l.origin == origin)
            .map(|l| l.text.as_str())
            .collect()
    }

    /// Commit `name` in the repository at `root/sub`, made if it isn't there,
    /// and return the commit.
    fn commit_in_sub(root: &Path, name: &str) -> String {
        let sub = root.join("sub");
        if !sub.exists() {
            std::fs::create_dir(&sub).unwrap();
            run_git(&sub, &["init", "-q", "--initial-branch=main"]);
        }
        std::fs::write(sub.join(name), name).unwrap();
        run_git(&sub, &["add", "."]);
        run_git(&sub, &["commit", "-q", "-m", name]);
        head_of(&sub)
    }

    fn head_of(repo: &Path) -> String {
        run_git(repo, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// What `model` says of each file: its paths, its status and, for a
    /// submodule, its commits.
    type Said = (Option<String>, Option<String>, FileStatus, DiffKind);
    fn said(model: anyhow::Result<DiffModel>) -> Vec<Said> {
        model
            .expect("a diff")
            .files
            .into_iter()
            .map(|f| (f.old_path, f.new_path, f.status, f.kind))
            .collect()
    }

    fn sub(old: Option<&str>, new: Option<&str>, status: FileStatus) -> Said {
        let path = |id: Option<&str>| id.map(|_| "sub".to_owned());
        let kind = DiffKind::Submodule {
            old: old.unwrap_or_default().to_owned(),
            new: new.unwrap_or_default().to_owned(),
        };
        (path(old), path(new), status, kind)
    }

    /// Every scope of the repository at `root`: `gD`, `gu`, `gd`, `gm`.
    fn every_scope(root: &Path) -> [Vec<Said>; 4] {
        [
            said(diff_cached(root, &[])),
            said(diff_index_to_worktree(root, &[])),
            said(diff_head_to_worktree(root, &[])),
            said(diff_since_base(root, Some("main"), &[]).map(|diff| diff.model)),
        ]
    }

    /// #2004: a submodule staged and not committed reads as one, with its
    /// commit, in each scope that compares it with `HEAD`. `gu` leaves it
    /// out: the commit checked out there is the staged one.
    #[test]
    fn a_gitlink_only_in_the_index_reads_as_a_submodule_in_every_scope() {
        let (_tmp, root) = repo_with_commit();
        let c1 = commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);

        let added = || vec![sub(None, Some(&c1), FileStatus::Added)];
        assert_eq!(every_scope(&root), [added(), vec![], added(), added()]);
    }

    /// A commit made in the submodule after it was staged is `gu`'s change,
    /// and what `gd` and `gm` show, as `gD` keeps the staged one.
    #[test]
    fn a_commit_made_in_a_staged_submodule_reads_as_its_change() {
        let (_tmp, root) = repo_with_commit();
        let c1 = commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);
        let c2 = commit_in_sub(&root, "two");

        let added = |id: &str| vec![sub(None, Some(id), FileStatus::Added)];
        let moved = vec![sub(Some(&c1), Some(&c2), FileStatus::Modified)];
        assert_eq!(
            every_scope(&root),
            [added(&c1), moved, added(&c2), added(&c2)]
        );
    }

    /// A staged submodule whose directory is gone: `gu` shows it removed, and
    /// there's nothing to show against `HEAD`, which never had it.
    #[test]
    fn a_staged_submodule_with_no_directory_reads_as_removed() {
        let (_tmp, root) = repo_with_commit();
        let c1 = commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);
        std::fs::remove_dir_all(root.join("sub")).unwrap();

        let added = vec![sub(None, Some(&c1), FileStatus::Added)];
        let removed = vec![sub(Some(&c1), None, FileStatus::Deleted)];
        assert_eq!(every_scope(&root), [added, removed, vec![], vec![]]);
    }

    /// A committed submodule, moved on, staged there, then removed from the
    /// index, reads as one at each step.
    #[test]
    fn a_committed_submodules_changes_read_as_a_submodules() {
        let (_tmp, root) = repo_with_commit();
        let c1 = commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);
        run_git(&root, &["commit", "-q", "-m", "add sub"]);
        assert_eq!(every_scope(&root), [vec![], vec![], vec![], vec![]]);

        let c2 = commit_in_sub(&root, "two");
        let moved = || vec![sub(Some(&c1), Some(&c2), FileStatus::Modified)];
        assert_eq!(every_scope(&root), [vec![], moved(), moved(), moved()]);

        run_git(&root, &["add", "sub"]);
        assert_eq!(every_scope(&root), [moved(), vec![], moved(), moved()]);

        std::fs::remove_dir_all(root.join("sub")).unwrap();
        run_git(&root, &["rm", "-q", "--cached", "sub"]);
        let removed = || vec![sub(Some(&c1), None, FileStatus::Deleted)];
        assert_eq!(
            every_scope(&root),
            [removed(), vec![], removed(), removed()]
        );
    }

    /// A change inside a submodule that isn't committed there leaves it at the
    /// same commit, so no scope lists it.
    #[test]
    fn an_uncommitted_change_inside_a_submodule_is_not_listed() {
        let (_tmp, root) = repo_with_commit();
        commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);
        run_git(&root, &["commit", "-q", "-m", "add sub"]);
        std::fs::write(root.join("sub/one"), "edited").unwrap();

        assert_eq!(every_scope(&root), [vec![], vec![], vec![], vec![]]);
    }

    /// A submodule moved to another path and staged is one renamed, in the
    /// scopes that pair a staged rename.
    #[test]
    fn a_staged_move_of_a_submodule_reads_as_a_renamed_submodule() {
        let (_tmp, root) = repo_with_commit();
        let c1 = commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);
        run_git(&root, &["commit", "-q", "-m", "add sub"]);
        std::fs::rename(root.join("sub"), root.join("moved")).unwrap();
        run_git(&root, &["rm", "-q", "--cached", "sub"]);
        run_git(&root, &["add", "moved"]);

        let renamed = || {
            vec![(
                Some("sub".to_owned()),
                Some("moved".to_owned()),
                FileStatus::Renamed { similarity: 100 },
                DiffKind::Submodule {
                    old: c1.clone(),
                    new: c1.clone(),
                },
            )]
        };
        assert_eq!(
            every_scope(&root),
            [renamed(), vec![], renamed(), renamed()]
        );
    }

    /// What each scope of the repository at `root` shows, as the pager draws
    /// it: `gD`, `gu`, `gd`, `gm`.
    fn every_scope_drawn(root: &Path) -> [String; 4] {
        use crate::ui::{diff_render, theme::Theme};
        [
            diff_cached(root, &[]).unwrap(),
            diff_index_to_worktree(root, &[]).unwrap(),
            diff_head_to_worktree(root, &[]).unwrap(),
            diff_since_base(root, Some("main"), &[]).unwrap().model,
        ]
        .map(|model| {
            let (theme, layout) = (Theme::default(), diff_render::DiffLayout::Unified);
            diff_render::render_diff(&model, &theme, layout, 80)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// A file whose only change is its line endings, or the newline at its end,
    /// is listed in each scope it differs in, and one whose last line has no
    /// newline says so below it, in the side it is on.
    #[test]
    fn a_change_of_line_ends_alone_is_drawn_in_every_scope() {
        const NONE: &str = "\\ No newline at end of file";
        let (_t, root) = empty_repo();
        std::fs::write(root.join("ends.txt"), "a\r\nb\r\n").unwrap();
        std::fs::write(root.join("last.txt"), "a\nb\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "c1"]);
        run_git(&root, &["checkout", "-q", "-b", "work"]);
        std::fs::write(root.join("ends.txt"), "a\nb\n").unwrap();
        std::fs::write(root.join("last.txt"), "a\nb").unwrap();
        let ends = "-a\r\n-b\r\n+a\n+b\n";
        let last = format!(" a\n-b\n+b\n{NONE}");
        let [staged, unstaged, working, base] = every_scope_drawn(&root);
        assert_eq!(staged, "No changes.");
        for drawn in [&unstaged, &working, &base] {
            assert!(drawn.contains(ends) && drawn.ends_with(&last), "{drawn:?}");
        }
        run_git(&root, &["add", "."]);
        let [staged, unstaged, ..] = every_scope_drawn(&root);
        assert_eq!((staged, unstaged.as_str()), (working, "No changes."));

        use crate::ui::{diff_render, theme::Theme};
        let model = diff_cached(&root, &["last.txt".into()]).unwrap();
        let layout = diff_render::DiffLayout::SideBySide;
        let rows = diff_render::render_diff(&model, &Theme::default(), layout, 101);
        let row = rows.last().unwrap().to_string();
        let (left, right) = row.split_once('\u{2502}').unwrap();
        assert_eq!((left.trim(), right.trim()), ("", NONE));
    }

    /// #2510: a submodule both branches moved, each its own way, is in
    /// conflict after the merge, and every scope says so and names both
    /// commits, wherever the submodule itself is at.
    #[test]
    fn a_submodule_in_conflict_is_listed_in_every_scope() {
        let (_tmp, root) = repo_with_commit();
        let commit_sub = |name: &str| {
            let id = commit_in_sub(&root, name);
            run_git(&root, &["add", "sub"]);
            run_git(&root, &["commit", "-q", "-m", name]);
            id
        };
        let base = commit_sub("base");
        run_git(&root, &["checkout", "-q", "-b", "other"]);
        let theirs = commit_sub("theirs");
        run_git(&root, &["checkout", "-q", "main"]);
        run_git(&root.join("sub"), &["reset", "-q", "--hard", &base]);
        let ours = commit_sub("ours");
        let merge = crate::git::test_support::git_command(&root)
            .args(["merge", "-q", "other"])
            .fork_output()
            .unwrap();
        assert!(!merge.status.success(), "premise: {merge:?}");
        let status = run_git(&root, &["status", "--porcelain"]);
        assert_eq!(status, "UU sub\n", "premise");

        let said = format!(
            "modified   sub\nSubmodule in conflict: ours {}, theirs {}",
            &ours[..7],
            &theirs[..7]
        );
        assert_eq!(every_scope_drawn(&root), [(); 4].map(|()| said.clone()));

        run_git(&root.join("sub"), &["checkout", "-q", &theirs]);
        assert_eq!(every_scope_drawn(&root), [(); 4].map(|()| said.clone()));
        std::fs::remove_dir_all(root.join("sub")).unwrap();
        assert_eq!(every_scope_drawn(&root), [(); 4].map(|()| said.clone()));

        // Taking a side ends it.
        run_git(
            &root,
            &["update-index", "--cacheinfo", &format!("160000,{ours},sub")],
        );
        let after = every_scope_drawn(&root).join("\n");
        assert!(!after.contains("conflict"), "{after}");
    }

    /// A file put where a submodule was: the working-tree scopes show the
    /// file's own lines, never the commit read as text.
    #[test]
    fn a_file_in_a_submodules_place_reads_as_a_type_change() {
        let (_tmp, root) = repo_with_commit();
        commit_in_sub(&root, "one");
        run_git(&root, &["add", "sub"]);
        run_git(&root, &["commit", "-q", "-m", "add sub"]);
        std::fs::remove_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub"), "a file\n").unwrap();

        for model in [
            diff_index_to_worktree(&root, &[]).unwrap(),
            diff_head_to_worktree(&root, &[]).unwrap(),
        ] {
            assert_eq!(model.files[0].status, FileStatus::TypeChange, "{model:?}");
            let hunks = text_hunks(&model, "sub");
            assert_eq!(origin_texts(hunks, LineOrigin::Add), ["a file"]);
            assert_eq!(origin_texts(hunks, LineOrigin::Remove), [] as [&str; 0]);
        }
    }

    /// The `paths` filter restricts the working-tree diff to the selected
    /// file/subtree (what `gd` on a cursor file/folder relies on): a subtree
    /// filter keeps only files under it, a single-file filter keeps only that
    /// file, and an empty filter is "everything". (Guards against a regression
    /// in the scoping itself; the `gd`-shows-stale-diff bug was actually in the
    /// pager close path, not here — see `pager_stream` tests.)
    #[test]
    fn paths_filter_scopes_working_diff_to_selection() {
        let (_t, root) = repo_with_commit();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/inner.txt"), "x\n").unwrap();
        std::fs::write(root.join("top.txt"), "y\n").unwrap();
        std::fs::write(root.join("f.txt"), "a\nb\nC\nd\ne\n").unwrap();

        let names = |m: &crate::git::model::DiffModel| {
            let mut v: Vec<String> = m
                .files
                .iter()
                .map(|f| {
                    f.new_path
                        .clone()
                        .or_else(|| f.old_path.clone())
                        .unwrap_or_default()
                })
                .collect();
            v.sort();
            v
        };

        let all = diff_head_to_worktree(&root, &[]).expect("all");
        assert_eq!(
            names(&all),
            vec![
                "f.txt".to_string(),
                "sub/inner.txt".to_string(),
                "top.txt".to_string()
            ]
        );

        let scoped_sub = diff_head_to_worktree(&root, &["sub".to_string()]).expect("sub");
        assert_eq!(names(&scoped_sub), vec!["sub/inner.txt".to_string()]);

        let scoped_f = diff_head_to_worktree(&root, &["f.txt".to_string()]).expect("f");
        assert_eq!(names(&scoped_f), vec!["f.txt".to_string()]);
    }

    #[test]
    fn working_added_modified_deleted_structure() {
        let (_t, root) = repo_with_commit();
        // Add a new untracked file.
        std::fs::write(root.join("added.txt"), "new1\nnew2\n").unwrap();
        // Modify the tracked file: change line "c" → "C", around context.
        std::fs::write(root.join("f.txt"), "a\nb\nC\nd\ne\n").unwrap();
        // Delete another tracked file.
        std::fs::write(root.join("gone.txt"), "x\n").unwrap();
        run_git(&root, &["add", "gone.txt"]);
        run_git(&root, &["commit", "-q", "-m", "add gone"]);
        std::fs::remove_file(root.join("gone.txt")).unwrap();

        let model = diff_head_to_worktree(&root, &[]).expect("model");
        assert_eq!(model.files.len(), 3, "files: {:?}", model.files);
        assert!(!model.truncated);

        // Added file: status Added, all-add lines, no old path.
        let added = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("added.txt"))
            .unwrap();
        assert_eq!(added.status, FileStatus::Added);
        assert_eq!(added.old_path, None);
        assert_eq!(added.lang_hint, "txt");
        let DiffKind::Text(hunks) = &added.kind else {
            panic!("added not text");
        };
        assert_eq!(origin_texts(hunks, LineOrigin::Add), vec!["new1", "new2"]);
        assert_eq!(origin_texts(hunks, LineOrigin::Remove), [] as [&str; 0]);
        assert_eq!(origin_texts(hunks, LineOrigin::Context), [] as [&str; 0]);

        // Deleted file: status Deleted, no new path.
        let deleted = model
            .files
            .iter()
            .find(|f| f.old_path.as_deref() == Some("gone.txt"))
            .unwrap();
        assert_eq!(deleted.status, FileStatus::Deleted);
        assert_eq!(deleted.new_path, None);

        // Modified file: one remove "c", one add "C", surrounding context, and
        // a single hunk with the right line numbers.
        let modf = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("f.txt"))
            .unwrap();
        assert_eq!(modf.status, FileStatus::Modified);
        let DiffKind::Text(hunks) = &modf.kind else {
            panic!("modified not text");
        };
        assert_eq!(hunks.len(), 1, "expected one hunk");
        let h = &hunks[0];
        // file is only 5 lines, so context is clamped: a,b (context), -c, +C,
        // d,e (context). Both sides start at line 1.
        assert_eq!(h.old_start, 1);
        assert_eq!(h.new_start, 1);
        assert_eq!(origin_texts(hunks, LineOrigin::Remove), vec!["c"]);
        assert_eq!(origin_texts(hunks, LineOrigin::Add), vec!["C"]);
        assert_eq!(
            origin_texts(hunks, LineOrigin::Context),
            vec!["a", "b", "d", "e"]
        );
    }

    #[test]
    fn working_add_and_remove_lines() {
        // A modification that both adds and removes lines (not a 1:1 swap):
        // remove "b", add two lines after "a".
        let (_t, root) = repo_with_commit();
        std::fs::write(root.join("f.txt"), "a\nX\nY\nc\nd\ne\n").unwrap();
        let model = diff_head_to_worktree(&root, &[]).expect("model");
        let hunks = text_hunks(&model, "f.txt");
        assert_eq!(hunks.len(), 1);
        assert_eq!(origin_texts(hunks, LineOrigin::Remove), vec!["b"]);
        assert_eq!(origin_texts(hunks, LineOrigin::Add), vec!["X", "Y"]);
    }

    #[test]
    fn working_rename_detected_with_similarity() {
        let (_t, root) = empty_repo();
        // A file with enough content that a rename is >50% similar.
        let body = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\n";
        std::fs::write(root.join("orig.txt"), body).unwrap();
        run_git(&root, &["add", "orig.txt"]);
        run_git(&root, &["commit", "-q", "-m", "add orig"]);
        // Rename via git so it's staged (working-tree scope sees staged too).
        run_git(&root, &["mv", "orig.txt", "renamed.txt"]);

        let model = diff_head_to_worktree(&root, &[]).expect("model");
        let renamed = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("renamed.txt"))
            .unwrap_or_else(|| panic!("no rename FileDiff: {:?}", model.files));
        match renamed.status {
            FileStatus::Renamed { similarity } => {
                assert!(
                    similarity >= 50,
                    "similarity should be >=50, got {similarity}"
                );
                assert_eq!(renamed.old_path.as_deref(), Some("orig.txt"));
            }
            other => panic!("expected Renamed, got {other:?}"),
        }
    }

    /// A staged rename is found by either of its names, as an agent may ask for
    /// a file by the name it had (#2790).
    #[test]
    fn a_staged_rename_is_found_by_its_old_name_too() {
        let (_t, root) = empty_repo();
        let body = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\n";
        std::fs::create_dir(root.join("old")).unwrap();
        std::fs::write(root.join("old/orig.txt"), body).unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "add orig"]);
        run_git(&root, &["mv", "old/orig.txt", "renamed.txt"]);

        let mut wrong = Vec::new();
        for path in ["old/orig.txt", "old", "renamed.txt"] {
            let only = [path.to_string()];
            let scopes = [
                ("cached", diff_cached(&root, &only)),
                ("head", diff_head_to_worktree(&root, &only)),
            ];
            for (scope, model) in scopes {
                let files = model.expect("a diff").files;
                let names: Vec<_> = (files.iter())
                    .map(|f| (f.old_path.as_deref(), f.new_path.as_deref()))
                    .collect();
                if names != [(Some("old/orig.txt"), Some("renamed.txt"))] {
                    wrong.push(format!("{path} in {scope}: {names:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A file written at a staged rename's old name, as when `foo.rs` becomes
    /// `foo/mod.rs` and a new `foo.rs` takes its place, is a change of its own:
    /// `HEAD`'s file there is modified, and the new name is an addition (#2790).
    #[test]
    fn a_new_file_at_a_staged_renames_old_name_is_shown() {
        let (_t, root) = empty_repo();
        let body = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\n";
        std::fs::write(root.join("orig.txt"), body).unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "add orig"]);
        run_git(&root, &["mv", "orig.txt", "renamed.txt"]);
        std::fs::write(root.join("orig.txt"), "a new file\n").unwrap();

        let modified = (Some("orig.txt"), Some("orig.txt"));
        let added = (None, Some("renamed.txt"));
        let mut wrong = Vec::new();
        for (paths, want) in [
            (vec![], vec![modified, added]),
            (vec!["orig.txt".to_string()], vec![modified]),
            (vec!["renamed.txt".to_string()], vec![added]),
        ] {
            let files = diff_head_to_worktree(&root, &paths).expect("a diff").files;
            let names: Vec<_> = (files.iter())
                .map(|f| (f.old_path.as_deref(), f.new_path.as_deref()))
                .collect();
            if names != want {
                wrong.push(format!("{paths:?}: {names:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn working_unstaged_rename_shows_both_delete_and_add() {
        let (_t, root) = empty_repo();
        let body = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\n";
        std::fs::write(root.join("orig.txt"), body).unwrap();
        run_git(&root, &["add", "orig.txt"]);
        run_git(&root, &["commit", "-q", "-m", "add orig"]);
        // Filesystem rename WITHOUT staging. `git diff HEAD` (+ new) reports
        // orig.txt as DELETED and renamed.txt as ADDED — it never pairs an
        // untracked destination as a rename. The `gd` model must surface BOTH;
        // the old code dropped the deletion side (only the addition showed).
        std::fs::rename(root.join("orig.txt"), root.join("renamed.txt")).unwrap();

        let model = diff_head_to_worktree(&root, &[]).expect("model");
        let deleted = model
            .files
            .iter()
            .find(|f| f.old_path.as_deref() == Some("orig.txt"))
            .unwrap_or_else(|| panic!("deletion side dropped: {:?}", model.files));
        assert_eq!(deleted.status, FileStatus::Deleted);
        assert_eq!(deleted.new_path, None);

        let added = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("renamed.txt"))
            .unwrap_or_else(|| panic!("addition side missing: {:?}", model.files));
        assert_eq!(added.status, FileStatus::Added);
        assert_eq!(added.old_path, None);
    }

    #[test]
    fn working_binary_file_flagged() {
        let (_t, root) = repo_with_commit();
        // A file with NUL bytes → gix classifies it binary.
        std::fs::write(root.join("blob.bin"), [0u8, 159, 146, 150, 0, 1, 2]).unwrap();
        let model = diff_head_to_worktree(&root, &[]).expect("model");
        let bin = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("blob.bin"))
            .unwrap_or_else(|| panic!("no binary FileDiff: {:?}", model.files));
        assert_eq!(bin.kind, DiffKind::Binary, "should be binary");
    }

    #[test]
    fn working_empty_when_clean() {
        let (_t, root) = repo_with_commit();
        let model = diff_head_to_worktree(&root, &[]).expect("model");
        assert!(model.files.is_empty(), "clean tree: {:?}", model.files);
        assert!(!model.truncated);
    }

    #[test]
    fn cached_shows_staged_working_shows_staged_plus_unstaged() {
        let (_t, root) = repo_with_commit();
        // Stage one change.
        std::fs::write(root.join("f.txt"), "a\nb\nc\nd\nE\n").unwrap();
        run_git(&root, &["add", "f.txt"]);

        // diff_cached sees the staged "E".
        let cached = diff_cached(&root, &[]).expect("cached");
        assert_eq!(
            origin_texts(text_hunks(&cached, "f.txt"), LineOrigin::Add),
            vec!["E"],
            "cached should show staged E"
        );

        // diff_head_to_worktree also sees it (HEAD vs worktree).
        let working = diff_head_to_worktree(&root, &[]).expect("working");
        assert_eq!(
            origin_texts(text_hunks(&working, "f.txt"), LineOrigin::Add),
            vec!["E"]
        );

        // Add a further UNSTAGED edit on top: working reflects both (the new
        // worktree state vs HEAD), cached still only the staged "E".
        std::fs::write(root.join("f.txt"), "a\nB\nc\nd\nE\n").unwrap();
        let working2 = diff_head_to_worktree(&root, &[]).expect("working2");
        assert_eq!(
            origin_texts(text_hunks(&working2, "f.txt"), LineOrigin::Add),
            vec!["B", "E"],
            "working should reflect staged+unstaged"
        );

        let cached2 = diff_cached(&root, &[]).expect("cached2");
        assert_eq!(
            origin_texts(text_hunks(&cached2, "f.txt"), LineOrigin::Add),
            vec!["E"],
            "cached unaffected by later unstaged edit"
        );
    }

    /// The requirement behind `gu` (Spencer's ask): the index↔worktree diff
    /// shows ONLY what changed *since* you staged. Stage line `E`, then make a
    /// further unstaged edit `B`. `diff_index_to_worktree` must surface `B`
    /// alone — the already-staged `E` must NOT appear (that's the gap `gd`
    /// (everything-vs-HEAD) and `gD` (staged-vs-HEAD) both leave open).
    #[test]
    fn index_to_worktree_shows_only_post_stage_changes() {
        let (_t, root) = repo_with_commit();
        std::fs::write(root.join("f.txt"), "a\nb\nc\nd\nE\n").unwrap();
        run_git(&root, &["add", "f.txt"]);
        // Further UNSTAGED edit on top of the staged content.
        std::fs::write(root.join("f.txt"), "a\nB\nc\nd\nE\n").unwrap();

        let unstaged = diff_index_to_worktree(&root, &[]).expect("unstaged");
        let adds = origin_texts(text_hunks(&unstaged, "f.txt"), LineOrigin::Add);
        assert_eq!(
            adds,
            vec!["B"],
            "index↔worktree must show only the post-stage edit B, not staged E: {adds:?}"
        );
        // And the removed side is the staged `b`, not HEAD's `b` — confirming the
        // OLD side is the index, not HEAD.
        assert_eq!(
            origin_texts(text_hunks(&unstaged, "f.txt"), LineOrigin::Remove),
            vec!["b"]
        );
    }

    /// Negative: a file staged but NOT further modified has nothing to show in
    /// the index↔worktree diff (its worktree matches the index) — even though
    /// `gd`/`gD` both list it. Guards the whole point of the scope: it's the
    /// *unstaged* delta, never the staged content.
    #[test]
    fn index_to_worktree_ignores_a_purely_staged_file() {
        let (_t, root) = repo_with_commit();
        std::fs::write(root.join("f.txt"), "a\nb\nc\nd\nE\n").unwrap();
        run_git(&root, &["add", "f.txt"]);

        // Staged-vs-HEAD and everything-vs-HEAD both see the staged change…
        assert_ne!(
            diff_cached(&root, &[]).expect("cached").files,
            [] as [crate::git::model::FileDiff; 0]
        );
        assert_ne!(
            diff_head_to_worktree(&root, &[]).expect("working").files,
            [] as [crate::git::model::FileDiff; 0]
        );
        // …but the plain `git diff` (index↔worktree) is clean.
        let unstaged = diff_index_to_worktree(&root, &[]).expect("unstaged");
        assert!(
            unstaged.files.is_empty(),
            "purely-staged file must not appear in index↔worktree: {:?}",
            unstaged.files
        );
        assert!(!unstaged.truncated);
    }

    /// An untracked file the agent creates after staging shows as an addition,
    /// and a tracked file deleted on disk shows as a deletion — both surfaced
    /// by `diff_index_to_worktree` exactly as `gd` surfaces them.
    #[test]
    fn index_to_worktree_surfaces_untracked_add_and_worktree_delete() {
        let (_t, root) = repo_with_commit();
        std::fs::write(root.join("new.txt"), "fresh\n").unwrap();
        std::fs::remove_file(root.join("f.txt")).unwrap();

        let model = diff_index_to_worktree(&root, &[]).expect("model");

        let added = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("new.txt"))
            .unwrap_or_else(|| panic!("untracked addition missing: {:?}", model.files));
        assert_eq!(added.status, FileStatus::Added);
        assert_eq!(added.old_path, None);

        let deleted = model
            .files
            .iter()
            .find(|f| f.old_path.as_deref() == Some("f.txt"))
            .unwrap_or_else(|| panic!("worktree deletion missing: {:?}", model.files));
        assert_eq!(deleted.status, FileStatus::Deleted);
        assert_eq!(deleted.new_path, None);
    }

    #[test]
    fn show_head_commit_meta_and_diff() {
        let (_t, root) = repo_with_commit();
        // Second commit modifies f.txt: c → c2.
        std::fs::write(root.join("f.txt"), "a\nb\nc2\nd\ne\n").unwrap();
        run_git(&root, &["add", "f.txt"]);
        run_git(
            &root,
            &[
                "commit",
                "-q",
                "-m",
                "tweak c\n\nbody line one\nbody line two",
            ],
        );

        let (meta, model) = show_model(&root, "HEAD").expect("show HEAD");
        assert_eq!(meta.author, "Ada");
        assert_eq!(meta.email, "ada@example.com");
        assert_eq!(meta.subject, "tweak c");
        assert_eq!(meta.body, "body line one\nbody line two");
        assert_eq!(meta.id.len(), 40);
        assert_eq!(meta.short_id.len(), 7);
        assert!(meta.id.starts_with(&meta.short_id));
        assert_ne!(meta.time, "");
        // Cross-check the full id against git.
        let git_head = run_git(&root, &["rev-parse", "HEAD"]).trim().to_string();
        assert_eq!(meta.id, git_head);

        // The diff has one file with the c → c2 swap.
        let hunks = text_hunks(&model, "f.txt");
        assert_eq!(hunks.len(), 1);
        assert_eq!(origin_texts(hunks, LineOrigin::Remove), vec!["c"]);
        assert_eq!(origin_texts(hunks, LineOrigin::Add), vec!["c2"]);
    }

    #[test]
    fn show_root_commit_is_all_additions() {
        let (_t, root) = repo_with_commit(); // single root commit creating f.txt
        let git_head = run_git(&root, &["rev-parse", "HEAD"]).trim().to_string();
        let (meta, model) = show_model(&root, &git_head).expect("show root");
        assert_eq!(meta.subject, "c1");

        let file = model
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("f.txt"))
            .unwrap();
        assert_eq!(file.status, FileStatus::Added, "root commit file is Added");
        let DiffKind::Text(hunks) = &file.kind else {
            panic!("root file not text");
        };
        // Every line is an addition (parent = empty tree).
        assert_eq!(
            origin_texts(hunks, LineOrigin::Add),
            vec!["a", "b", "c", "d", "e"]
        );
        assert_eq!(origin_texts(hunks, LineOrigin::Remove), [] as [&str; 0]);
    }

    #[test]
    fn path_filter_restricts_files() {
        let (_t, root) = repo_with_commit();
        std::fs::write(root.join("f.txt"), "a\nb\nc\nd\nE\n").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("g.txt"), "g\n").unwrap();

        // No filter: both the modified f.txt and the untracked sub/g.txt show.
        let all = diff_head_to_worktree(&root, &[]).expect("all");
        assert!(all.files.len() >= 2);

        // Filter to sub/: only the file under sub/.
        let only_sub = diff_head_to_worktree(&root, &["sub".to_string()]).expect("sub");
        assert!(
            only_sub
                .files
                .iter()
                .all(|f| f.new_path.as_deref().is_some_and(|p| p.starts_with("sub/"))),
            "filter leaked: {:?}",
            only_sub.files
        );
    }

    /// `.` is how an agent names the whole of a repository, and `./f.txt` a
    /// file of it.
    #[test]
    fn a_dot_names_the_whole_repository_in_every_scope() {
        let (_t, root) = repo_with_commit();
        std::fs::write(root.join("f.txt"), "staged\n").unwrap();
        run_git(&root, &["add", "."]);
        std::fs::write(root.join("f.txt"), "and edited\n").unwrap();
        for path in [".", "./", "./f.txt", "f.txt"] {
            let only = [path.to_string()];
            let found = [
                diff_cached(&root, &only),
                diff_index_to_worktree(&root, &only),
                diff_head_to_worktree(&root, &only),
            ]
            .map(|model| model.expect("a diff").files.len());
            assert_eq!(found, [1; 3], "{path}");
        }
        for path in ["", "./other", "/", ".."] {
            let found = diff_cached(&root, &[path.to_string()]).expect("a diff");
            assert_eq!(found.files.len(), 0, "{path:?}");
        }
    }

    /// The repository [`a_diff_from_a_folder_that_is_gone_alone`] reads.
    const READ_FROM_NOWHERE: &str = "SPYC_TEST_GIT_READ_FROM_NOWHERE";

    /// A process whose own directory was removed opens no repository, wherever
    /// that is, and the reason says so. It has a process of its own, as the
    /// directory is every test's.
    #[test]
    fn a_diff_from_a_folder_that_is_gone_says_so() {
        let (_t, root) = repo_with_commit();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "git::diff_model::tests::a_diff_from_a_folder_that_is_gone_alone",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(READ_FROM_NOWHERE, &root)
            .fork_output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains("1 passed"), "{said}");
        assert!(said.contains("with the folder spyc runs in gone"), "{said}");
    }

    /// The read of [`a_diff_from_a_folder_that_is_gone_says_so`].
    #[test]
    #[ignore = "run in a process of its own: it moves its process's directory"]
    fn a_diff_from_a_folder_that_is_gone_alone() {
        let Some(root) = std::env::var_os(READ_FROM_NOWHERE).map(PathBuf::from) else {
            return;
        };
        let gone = tempfile::tempdir().unwrap();
        std::env::set_current_dir(gone.path()).unwrap();
        gone.close().unwrap();
        let why = diff_head_to_worktree(&root, &[]).expect_err("no directory of its own");
        println!("{why:#}");
        std::env::set_current_dir(&root).unwrap();
        assert!(diff_head_to_worktree(&root, &[]).is_ok());
    }

    /// The repository [`the_git_reads_from_a_folder_of_it_alone`] reads.
    const READ_FROM_BELOW: &str = "SPYC_TEST_GIT_READS_FROM_BELOW";

    /// Each git read an agent's tool or the pager makes is of the whole
    /// repository it names, whichever folder spyc's process is in, as that is
    /// the one the user browses. The reads have a process of their own: moving
    /// this one would move every test beside it.
    #[test]
    fn the_git_reads_are_the_same_from_a_folder_below() {
        let (_t, root) = repo_with_commit();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/in.txt"), "in\n").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "c2"]);
        for (staged, then) in [("f.txt", "staged\n"), ("sub/in.txt", "staged below\n")] {
            std::fs::write(root.join(staged), then).unwrap();
        }
        std::fs::write(root.join("new.txt"), "new\n").unwrap();
        run_git(&root, &["add", "."]);
        std::fs::write(root.join("f.txt"), "staged, then edited\n").unwrap();
        std::fs::write(root.join("untracked.txt"), "u\n").unwrap();

        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "git::diff_model::tests::the_git_reads_from_a_folder_of_it_alone",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(READ_FROM_BELOW, &root)
            .fork_output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(said.contains("1 passed"), "{said}");
    }

    /// The reads of [`the_git_reads_are_the_same_from_a_folder_below`].
    #[test]
    #[ignore = "run in a process of its own: it moves its process's directory"]
    fn the_git_reads_from_a_folder_of_it_alone() {
        fn named(model: anyhow::Result<DiffModel>) -> Vec<String> {
            let files = model.expect("a diff").files;
            let name = |f: crate::git::model::FileDiff| f.new_path.or(f.old_path);
            files.into_iter().filter_map(name).collect()
        }
        fn reads(root: &Path) -> Vec<(&'static str, Vec<String>)> {
            let one = ["f.txt".to_string()];
            let base = |paths: &[String]| diff_since_base(root, Some("HEAD~1"), paths);
            let status = crate::git::status::repo_status(root).expect("a status");
            let mut status: Vec<_> = status.iter().map(|e| format!("{e:?}")).collect();
            // The walk's own order varies from run to run.
            status.sort();
            let log = crate::git::log::recent(root, 10).expect("a log");
            vec![
                ("staged", named(diff_cached(root, &[]))),
                ("staged, one path", named(diff_cached(root, &one))),
                ("unstaged", named(diff_index_to_worktree(root, &[]))),
                ("all", named(diff_head_to_worktree(root, &[]))),
                ("base", named(base(&[]).map(|b| b.model))),
                ("base, one path", named(base(&one).map(|b| b.model))),
                ("commit", named(show_model(root, "HEAD~1").map(|(_, m)| m))),
                ("status", status),
                ("log", log.into_iter().map(|c| c.id).collect()),
            ]
        }
        let Some(root) = std::env::var_os(READ_FROM_BELOW).map(PathBuf::from) else {
            return;
        };
        std::env::set_current_dir(&root).unwrap();
        let above = reads(&root);
        assert!(
            above.iter().all(|(_, found)| !found.is_empty()),
            "{above:?}"
        );
        std::env::set_current_dir(root.join("sub")).unwrap();
        assert_eq!(reads(&root), above);
    }
}
