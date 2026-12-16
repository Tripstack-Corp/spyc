//! The state root's check at spyc's start ([`settle_root`]): each folder in
//! it and above it this user's and closed to others, or spyc stops; the
//! root, checked, then held open.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::{close, hold, open_root, owner_name, private_dir, this_uid};

/// At spyc's start, before anything else: the state root and each directory
/// in it must be this user's. One of this user's open to others is closed
/// ([`close`]); one that is another's, or a link, is an error naming it and
/// its owner, and spyc stops: it runs nothing without its state.
///
/// The folders above the root up to `$HOME` are checked too: another user
/// who can write in one could swap the root for a link after this check.
/// One of this user's open to others is closed; another user's stops spyc.
/// The root, checked, is then held open, and every open under it walks
/// down from that handle.
pub fn settle_root() -> anyhow::Result<()> {
    match crate::state::state_root() {
        Some(root) => settle_root_at(&root),
        None => Ok(()),
    }
}

/// [`settle_root`] for the state root `root`, with `$HOME` from the
/// environment.
pub fn settle_root_at(root: &Path) -> anyhow::Result<()> {
    settle_root_in(root, std::env::var_os("HOME").map(PathBuf::from).as_deref())
}

/// [`settle_root`] for the state root `root` and the home `home`.
pub fn settle_root_in(root: &Path, home: Option<&Path>) -> anyhow::Result<()> {
    settle_parents(root, home)?;
    if root.symlink_metadata().is_err() {
        return Ok(());
    }
    settle_dir(root)?;
    let fd = open_root(root, false).with_context(|| {
        format!(
            "spyc's state directory isn't yours: {}. spyc stops here and runs nothing \
             without its state; check who made it",
            root.display()
        )
    })?;
    hold(root, fd);
    for entry in std::fs::read_dir(root).with_context(|| format!("read {}", root.display()))? {
        let entry = entry.with_context(|| format!("read {}", root.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("look at {}", path.display()))?;
        if kind.is_symlink() {
            use std::os::unix::fs::MetadataExt;
            let owner = path
                .symlink_metadata()
                .with_context(|| format!("look at {}", path.display()))?
                .uid();
            anyhow::bail!(
                "spyc's state directory holds a link: {}, made by {}. spyc stops here and runs \
                 nothing without its state; check who made it",
                path.display(),
                owner_name(owner)
            );
        }
        if kind.is_dir() {
            settle_dir(&path)?;
        }
    }
    Ok(())
}

/// Each folder above `root` and below `home`: this user's own closed to
/// others if it was open ([`close`]), another user's an error naming it and
/// its owner. A missing one is made `0700` when spyc first writes. A root
/// outside `home` is the user's own choice, and nothing above it is checked.
fn settle_parents(root: &Path, home: Option<&Path>) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let Some(home) = home.filter(|h| root.starts_with(h)) else {
        return Ok(());
    };
    let uid = this_uid();
    let mut at = root.parent();
    while let Some(dir) = at.filter(|d| *d != home && d.starts_with(home)) {
        match dir.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("look at {}", dir.display())),
            Ok(meta) if meta.uid() != uid => anyhow::bail!(
                "spyc's state directory isn't safe: {} above it belongs to {}, not this user \
                 (uid {uid}). spyc stops here and runs nothing without its state; check who \
                 made it",
                dir.display(),
                owner_name(meta.uid())
            ),
            Ok(meta) if meta.file_type().is_dir() => {
                close(dir).with_context(|| format!("close {} to other users", dir.display()))?;
            }
            // This user's own link: where it leads is theirs to choose.
            Ok(_) => {}
        }
        at = dir.parent();
    }
    Ok(())
}

/// `dir` closed to others if it is this user's, else why spyc stops.
fn settle_dir(dir: &Path) -> anyhow::Result<()> {
    if private_dir(dir).is_err() {
        close(dir).with_context(|| format!("close {} to other users", dir.display()))?;
    }
    private_dir(dir).with_context(|| {
        format!(
            "spyc's state directory isn't yours: {}. spyc stops here and runs nothing \
             without its state; check who made it",
            dir.display()
        )
    })
}
