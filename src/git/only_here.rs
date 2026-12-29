//! What goes with a worktree and isn't in its files: the commits that only its
//! own `HEAD` leads to, changes set aside for a rebase, and the commits of its
//! submodules, whose repositories are in its part of the main one.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use gix::bstr::ByteSlice;

/// The names that belong to one worktree and go with it.
const OWN_NAMES: [&str; 3] = ["refs/bisect/", "refs/worktree/", "refs/rewritten/"];

/// Refuse to delete the worktree `repo` is of while it has the only name of a
/// commit or holds changes that were set aside.
pub fn refuse(repo: &gix::Repository) -> anyhow::Result<()> {
    refuse_set_aside(repo.git_dir(), "the worktree")?;
    if let Some(commit) = on_no_name(repo).context("looking for what else has HEAD's commit")? {
        anyhow::bail!(
            "HEAD is at {}, which no branch or tag has: `git branch <name>` in it keeps it",
            commit.to_hex_with_len(7)
        );
    }
    let mut submodules = Vec::new();
    let modules = repo.git_dir().join("modules");
    repositories_in(&modules, &mut submodules)?;
    for dir in submodules {
        let name = dir.strip_prefix(&modules).unwrap_or(&dir).display();
        let look = || format!("looking for unpushed commits in the submodule {name}");
        let submodule = gix::open(&dir).with_context(look)?;
        if let Some(commit) = unpushed(&submodule).with_context(look)? {
            let commit = commit.to_hex_with_len(7);
            anyhow::bail!(
                "commit {commit} of the submodule {name} is on no branch fetched from its remote, \
                 and would go with the worktree: `git push origin {commit}:refs/heads/<name>` in \
                 the submodule keeps it. A stash counts too"
            );
        }
        refuse_set_aside(&dir, &format!("the submodule {name}"))?;
    }
    Ok(())
}

/// Refuse while the git folder `dir`, of what `place` says, has changes that
/// `--autostash` took out of the working tree, which looks clean without them.
fn refuse_set_aside(dir: &Path, place: &str) -> anyhow::Result<()> {
    let kept = [
        ("rebase-merge/autostash", "rebase"),
        ("rebase-apply/autostash", "rebase"),
        ("MERGE_AUTOSTASH", "merge"),
    ];
    for (file, command) in kept {
        let file = dir.join(file);
        let there =
            (file.try_exists()).with_context(|| format!("looking at {}", file.display()))?;
        anyhow::ensure!(
            !there,
            "a {command} under way in {place} has set changes aside: finish it, or \
             `git {command} --abort` there, and they come back"
        );
    }
    Ok(())
}

/// The commit a detached `HEAD` is at, where no name that stays leads to it.
fn on_no_name(repo: &gix::Repository) -> anyhow::Result<Option<gix::ObjectId>> {
    if !repo.head()?.is_detached() {
        return Ok(None);
    }
    let head = repo.head_id()?.detach();
    let stays = |name: &str| !OWN_NAMES.iter().any(|own| name.starts_with(own));
    beyond(repo, vec![head], commits_of(repo, stays)?)
}

/// A commit made in `repo` that a branch, the stash or `HEAD` leads to and no
/// branch of a remote does.
///
/// git checks a submodule out at a tag, or at a commit fetched by its id alone,
/// so there one that no branch has can still be the remote's. Where nothing was
/// made here, all but a stash is.
pub fn unpushed(repo: &gix::Repository) -> anyhow::Result<Option<gix::ObjectId>> {
    let remote = |name: &str| name.starts_with("refs/remotes/");
    let only_fetched = only_fetched(repo.git_dir());
    let mut tips = commits_of(repo, |name| {
        name == "refs/stash" || !only_fetched && name.starts_with("refs/heads/")
    })?;
    if !only_fetched && !repo.head()?.is_unborn() {
        tips.push(repo.head_id()?.detach());
    }
    beyond(repo, tips, commits_of(repo, remote)?)
}

/// Whether the repository at `git_dir` was cloned and its `HEAD` only moved
/// since, by `HEAD`'s log: a commit, a merge or a rebase writes a line of its
/// own there. A log that is gone or lost a line tells nothing, nor does it of
/// another worktree, which has its own.
fn only_fetched(git_dir: &Path) -> bool {
    let Ok(log) = std::fs::read(git_dir.join("logs/HEAD")) else {
        return false;
    };
    let mut at = None;
    for line in log.lines() {
        // The commit before, the one after and who; then a tab and what was done.
        let Some((ids, done)) = line.split_once_str("\t") else {
            return false;
        };
        let mut ids = ids.split_str(" ");
        let (from, to) = (ids.next(), ids.next());
        let fetched = match at {
            None => done.starts_with(b"clone: from "),
            Some(at) => {
                from == Some(at)
                    && (done.starts_with(b"checkout: moving from ")
                        || done.starts_with(b"reset: moving to "))
            }
        };
        let Some(to) = to.filter(|_| fetched) else {
            return false;
        };
        at = Some(to);
    }
    at.is_some() && matches!(git_dir.join("worktrees").try_exists(), Ok(false))
}

/// The commits that the names `wanted` picks lead to. One that leads to
/// something else holds none.
fn commits_of(
    repo: &gix::Repository,
    wanted: impl Fn(&str) -> bool,
) -> anyhow::Result<Vec<gix::ObjectId>> {
    let mut commits = Vec::new();
    for reference in repo.references()?.all()? {
        let mut reference = reference.map_err(|e| anyhow::anyhow!("reading a name: {e}"))?;
        if wanted(&reference.name().as_bstr().to_string())
            && let Ok(commit) = reference.peel_to_commit()
        {
            commits.push(commit.id);
        }
    }
    Ok(commits)
}

/// The first commit that `tips` lead to and `held` don't.
fn beyond(
    repo: &gix::Repository,
    mut tips: Vec<gix::ObjectId>,
    held: Vec<gix::ObjectId>,
) -> anyhow::Result<Option<gix::ObjectId>> {
    tips.retain(|tip| !held.contains(tip));
    if tips.is_empty() {
        return Ok(None);
    }
    let mut walk = repo.rev_walk(tips).with_hidden(held).all()?;
    let first = walk.next().transpose()?;
    Ok(first.map(|commit| commit.id))
}

/// The repositories in `dir`, a submodule's own submodules included. Its name
/// may have folders in it.
fn repositories_in(dir: &Path, found: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if super::discovery::is_git_folder(dir) {
        found.push(dir.to_path_buf());
        return repositories_in(&dir.join("modules"), found);
    }
    let listing = || format!("listing {}", dir.display());
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        entries => entries.with_context(listing)?,
    };
    for entry in entries {
        let entry = entry.with_context(listing)?;
        if entry.file_type().with_context(listing)?.is_dir() {
            repositories_in(&entry.path(), found)?;
        }
    }
    Ok(())
}
