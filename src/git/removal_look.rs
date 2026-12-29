//! The look at a working tree before it is deleted. A status leaves out what a
//! repository's settings have it pass over and a folder it can't list, which is
//! right for a view; here each would be deleted with nobody told.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use anyhow::Context;
use gix::bstr::ByteSlice;
use gix::index::entry::Flags;

use super::only_here;
use super::reach::Opened;
use super::status::{StatusEntry, status_and_unlisted};
use crate::ui::list_view::GitChange;

/// Refuse the worktree at `path` for any change in it, and for what can't be
/// looked at, a repository that can't be opened included: the user can still
/// delete the folder as any other, which keeps it in the graveyard.
pub fn refuse_unless_clean(path: &Path) -> std::io::Result<()> {
    let unsure = |e: anyhow::Error, way_on: &str| {
        std::io::Error::other(format!(
            "can't tell whether the worktree is clean{way_on}: {e:#}"
        ))
    };
    let repo = Opened::own(path)
        .map_err(|e| unsure(e, " (`R` on its folder moves it to the graveyard)"))?;
    let changed = changes(&repo).map_err(|e| unsure(e, ""))?;
    // Named, as `git status` may not list it.
    if let Some(first) = changed.iter().map(|entry| &entry.rela_path).min() {
        let more = match changed.len() - 1 {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        return Err(std::io::Error::other(format!(
            "worktree contains modified or untracked files: {first}{more}. Commit them, or delete \
             what you don't want"
        )));
    }
    only_here::refuse(&repo).map_err(|e| std::io::Error::other(format!("{e:#}")))
}

/// All that changed in the working tree of `repo`, a submodule with anything of
/// its own in it included, or what of it can't be looked at.
pub fn changes(repo: &Opened) -> anyhow::Result<Vec<StatusEntry>> {
    let workdir = repo.workdir().context("it has no working tree")?;
    let index = super::walk::index(repo)?;
    let unmarked = without_marks(workdir, &index);
    let by = unmarked.as_ref().unwrap_or(&index);
    let (mut entries, unlisted) = status_and_unlisted(repo, Some(by))?;
    if unlisted {
        return Err(unlisted_folder(repo));
    }
    let submodules = (index.entries().iter()).filter(|e| e.mode == gix::index::entry::Mode::COMMIT);
    for entry in submodules {
        let path = entry.path(&index).to_str_lossy().into_owned();
        let known = entries.iter().any(|e| e.rela_path == path);
        if !known
            && submodule_has_work(&workdir.join(&path), entry.id)
                .with_context(|| format!("looking into the submodule {path}"))?
        {
            entries.push(StatusEntry {
                rela_path: path,
                staged: None,
                unstaged: Some(GitChange::Modified),
                untracked: false,
            });
        }
    }
    for entry in &entries {
        ensure_named(workdir, entry)?;
    }
    Ok(entries)
}

/// The marks that have git pass over an entry: `git add -N`,
/// `update-index --assume-unchanged` and `--skip-worktree`, which a sparse
/// checkout sets too.
const MARKS: Flags = Flags::INTENT_TO_ADD
    .union(Flags::ASSUME_VALID)
    .union(Flags::SKIP_WORKTREE);

/// `index` with no mark on a file that is there, so that each is compared.
/// `None` where it has none.
fn without_marks(workdir: &Path, index: &gix::index::File) -> Option<gix::index::File> {
    let marked = |entry: &gix::index::Entry| entry.flags.intersects(MARKS);
    if !index.entries().iter().any(marked) {
        return None;
    }
    let mut index = index.clone();
    for (entry, path) in index.entries_mut_with_paths() {
        let there = || {
            let path = workdir.join(OsStr::from_bytes(path));
            path.symlink_metadata().is_ok()
        };
        if marked(entry) && there() {
            entry.flags.remove(MARKS);
        }
    }
    Some(index)
}

/// Refuse a file whose name spyc can't hold: it would be taken for one that
/// isn't there and deleted with no copy made.
fn ensure_named(workdir: &Path, entry: &StatusEntry) -> anyhow::Result<()> {
    let name = &entry.rela_path;
    let lost = name.contains(char::REPLACEMENT_CHARACTER)
        && entry.unstaged != Some(GitChange::Deleted)
        && workdir.join(name).symlink_metadata().is_err();
    anyhow::ensure!(!lost, "the name of {name} isn't UTF-8, so it can't be kept");
    Ok(())
}

/// Whether the submodule at `dir` has anything but `commit` in it.
fn submodule_has_work(dir: &Path, commit: gix::ObjectId) -> anyhow::Result<bool> {
    let empty = match std::fs::read_dir(dir) {
        Ok(mut files) => files.next().is_none(),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => true,
        Err(e) => return Err(e).context("listing it"),
    };
    if empty {
        return Ok(false);
    }
    // Files where none was checked out are the user's own.
    if !dir.join(".git").try_exists().context("looking for .git")? {
        return Ok(true);
    }
    let submodule = Opened::own(dir)?;
    let at = super::discovery::head_commit(&submodule)?.map(|head| head.id);
    // A clone added as it is has its history here, not in the main repository.
    Ok(at != Some(commit)
        || dir.join(".git").is_dir() && only_here::unpushed(&submodule)?.is_some()
        || !changes(&submodule)?.is_empty())
}

/// Which folder the walk of `repo` couldn't list. A status counts them alone; a
/// walk for deletion stops at the first and names it.
fn unlisted_folder(repo: &Opened) -> anyhow::Error {
    let walk = || -> anyhow::Result<()> {
        let options = repo.dirwalk_options()?.for_deletion(Some(<_>::default()));
        let index = super::walk::index(repo)?;
        let mut found = gix::dir::walk::delegate::Collect::default();
        let go_on = std::sync::atomic::AtomicBool::new(false);
        repo.dirwalk(&index, None::<&str>, &go_on, options, &mut found)?;
        Ok(())
    };
    let what = "a folder that git doesn't ignore can't be listed";
    match walk() {
        Err(why) => why.context(what),
        Ok(()) => anyhow::anyhow!(what),
    }
}
