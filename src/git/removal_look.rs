//! The look at a working tree before it is deleted. A status leaves out what a
//! repository's settings have it pass over and a folder it can't list, which is
//! right for a view; here each would be deleted with nobody told.

use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;
use gix::bstr::ByteSlice;

use super::reach::Opened;
use super::status::{StatusEntry, status_and_unlisted};
use crate::ui::list_view::GitChange;

/// All that changed in the working tree of `repo`, a submodule with anything of
/// its own in it included, or what of it can't be looked at.
pub fn changes(repo: &Opened) -> anyhow::Result<Vec<StatusEntry>> {
    let (mut entries, unlisted) = status_and_unlisted(repo)?;
    if unlisted {
        return Err(unlisted_folder(repo));
    }
    let workdir = repo.workdir().context("it has no working tree")?;
    let index = super::walk::index(repo)?;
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
    Ok(entries)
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
    Ok(at != Some(commit) || !changes(&submodule)?.is_empty())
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
