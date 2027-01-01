//! What arrives under a name where nothing is: a file put from the inventory, and
//! what an entry of the graveyard holds. Each is made whole in a copy's folder
//! ([`super::apart`]) and moved in from there, never over what another program put
//! at the name meanwhile.

use super::again::is_restored;
use super::apart::{Apart, There, UntilEnding, is_beside_a_file, reached};
use super::in_the_way::InTheWay;
use super::named::{Named as _, takes_names};
#[cfg(any(not(target_os = "macos"), test))]
use super::{Copies, copy_tree_by, remove_tree};
use super::{atomic, kept};
use crate::signals_elsewhere::SignalsElsewhere;
use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// Make a file at `at`, where nothing is, by `fill`, which is handed the path to
/// make it at, and the file itself where an empty one had to be made. One that fails
/// leaves nothing.
pub fn new_file<T>(
    at: &Path,
    apart: &mut Apart,
    fill: impl FnOnce(&Path, Option<File>) -> io::Result<T>,
) -> io::Result<T> {
    nothing_at(at)?;
    let (made, there) = apart.file_for(at, None)?;
    let there = match there {
        There::Empty(file) => Some(file),
        There::Nothing | There::Copy => None,
    };
    let filled = fill(&made, there).and_then(|filled| {
        reached("copy.made");
        move_new(&made, at, apart.had()).map(|()| filled)
    });
    apart.done(&made, filled.is_ok());
    filled
}

/// Unpack the tarball `from`, of a file or a folder `name`, into `dest`. A folder
/// that is there already takes what it hasn't got; anything else there refuses all
/// of it. One that fails leaves nothing. One whose process ends while the parts go into
/// such a folder leaves those that are in, and the next one brings the others.
pub fn unpack_new(from: impl io::Read, name: &str, dest: &Path) -> io::Result<()> {
    unpack_by(from, name, dest, None)
}

/// [`unpack_new`] of the tarball that `open` gives from its start. Where a path is too long
/// for the system beside its place, though not in it, the tree is unpacked further up.
pub fn unpack_where_it_fits<R: io::Read>(
    open: impl Fn() -> io::Result<R>,
    name: &str,
    dest: &Path,
) -> io::Result<()> {
    match unpack_new(open()?, name, dest) {
        Err(e) if e.kind() == io::ErrorKind::InvalidFilename => match fits_above(name, dest) {
            Some(above) => unpack_by(open()?, name, dest, Some(&above)),
            None => Err(e),
        },
        done => done,
    }
}

/// The nearest folder above where `name` in `dest` is unpacked that takes a new file, from
/// which a tree can be renamed to there and in which no path is longer than it is there.
fn fits_above(name: &str, dest: &Path) -> Option<PathBuf> {
    /// More than `/.spyc-copy-XXXXXX` has with what spyc makes in it.
    const APART: usize = 40;
    let at = dest.join(name);
    let joins = fs::symlink_metadata(&at).is_ok_and(|there| there.is_dir());
    let disk = |at: &Path| fs::metadata(at).ok().map(|there| there.dev());
    let its_own = disk(if joins { &at } else { dest })?;
    let room = dest.as_os_str().len().checked_sub(APART)?;
    let mut above = (dest.ancestors().skip(1)).take_while(|at| disk(at) == Some(its_own));
    let above = above.find(|at| at.as_os_str().len() <= room && takes_names(&at.join(name)));
    above.map(Path::to_path_buf)
}

/// [`unpack_new`], in a copy's folder in `above` when that is given.
fn unpack_by(from: impl io::Read, name: &str, dest: &Path, above: Option<&Path>) -> io::Result<()> {
    let at = dest.join(name);
    let there = fs::symlink_metadata(&at).is_ok_and(|there| there.is_dir());
    if !there {
        nothing_at(&at)?;
    }
    // Dropped after the folder: a signal's handler waits for this thread to remove it.
    let elsewhere = SignalsElsewhere::now();
    let mut apart = Apart::default();
    // In the folder it joins, which may be on another disk than `dest`, or be the
    // only one of the two that takes a new file.
    let mut refused = None;
    let own = if there { &at } else { dest };
    let tree = match apart.for_a_tree(above.unwrap_or(own), &elsewhere) {
        // An earlier restore may have brought all of it and closed the folder again.
        Err(e) if there && above.is_none() && e.kind() == io::ErrorKind::PermissionDenied => {
            refused = Some(e);
            apart.for_a_tree(dest, &elsewhere).at(dest)?
        }
        tree => tree.at(above.unwrap_or(own))?,
    };
    if above.is_some() {
        kept::gives_as(own, &tree);
    }
    unpack(from, name, &tree)?;
    let joined = move_all_in(&tree, dest).map_err(|e| match refused {
        Some(refused) if e.kind() == refused.kind() => refused,
        _ => e,
    });
    let joined = joined.at(&at)?;
    drop(apart);
    // Last, the innermost first: one may be read-only. A folder of another user's
    // that this one may write to keeps its own.
    for (folder, mode) in joined.into_iter().rev() {
        let _ = fs::set_permissions(folder, Permissions::from_mode(mode));
    }
    Ok(())
}

fn unpack(from: impl io::Read, name: &str, tree: &Path) -> io::Result<()> {
    let mut archive = tar::Archive::new(UntilEnding::new(from));
    archive.set_preserve_permissions(true);
    archive.set_preserve_mtime(true);
    archive.set_overwrite(false);
    archive.unpack(tree).map_err(|e| {
        let why = format!("{name}: {}", first_cause(&e));
        io::Error::new(e.kind(), why)
    })
}

/// Unpack the tarball `from`, of a file or a folder `name`, in a copy's folder in
/// `within`, and hand `take` the paths of what it holds, to move from there to the system
/// trash ([`super::flushed::kept_by_the_trash`]). The folder goes after, with what is still
/// in it.
#[cfg(not(target_os = "macos"))]
pub fn unpack_for(
    from: impl io::Read,
    name: &str,
    within: &Path,
    take: impl FnOnce(&[PathBuf]) -> io::Result<()>,
) -> io::Result<()> {
    // Dropped after the folder, as in `unpack_new`.
    let elsewhere = SignalsElsewhere::now();
    let mut apart = Apart::default();
    let tree = apart.for_a_tree(within, &elsewhere)?;
    unpack(from, name, &tree)?;
    let held = fs::read_dir(&tree)?.map(|entry| entry.map(|entry| entry.path()));
    super::flushed::kept_by_the_trash(&held.collect::<io::Result<Vec<_>>>()?, &tree, take)
}

/// Move `from` to `to`, where nothing is. To another disk it goes as a copy.
#[cfg(any(not(target_os = "macos"), test))]
pub fn move_or_copy_new(from: &Path, to: &Path) -> io::Result<()> {
    match move_new(from, to, None) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            nothing_at(to)?;
            // Of no kind: one that says a name is taken would be read as `to`'s.
            copy_over(from, to).map_err(|e| io::Error::other(e.to_string()))
        }
        done => done,
    }
}

/// Copy `from` to `to`, where nothing is, then remove it. One that can't be copied whole
/// stays as it was, with nothing at `to`. After any other error the copy is whole.
#[cfg(any(not(target_os = "macos"), test))]
pub fn copy_over(from: &Path, to: &Path) -> io::Result<()> {
    let mut copies = Copies::begin(&[(from, to)], &[], "move")?;
    let arrived = copy_tree_by(from, to, &mut copies).and_then(|()| copies.whole());
    if let Err(e) = arrived {
        let _ = remove_tree(to);
        return Err(e);
    }
    let removed = (copies.sources).remove_moved(from, to, &mut copies.skipped);
    copies.close();
    removed.and_then(|()| copies.whole())
}

/// What `e` says at its root: `tar`'s errors name only the file.
fn first_cause(e: &io::Error) -> String {
    let mut cause: &dyn std::error::Error = e;
    while let Some(under) = cause.source() {
        cause = under;
    }
    cause.to_string()
}

/// Move all that `tree` holds into `dest`, or, when some of it can't go, none. The
/// folders that were there, each with the mode it is to have.
fn move_all_in(tree: &Path, dest: &Path) -> io::Result<Vec<(PathBuf, u32)>> {
    let (mut moves, mut joined) = (Vec::new(), Vec::new());
    what_goes_where(tree, dest, &mut moves, &mut joined)?;
    if moves.is_empty() && joined.is_empty() {
        return Err(io::Error::other("there is nothing in its archive"));
    }
    for (n, (from, to)) in moves.iter().enumerate() {
        if n == 1 {
            reached("restore.joins");
        }
        if let Err(e) = move_new(from, to, None) {
            if went_along(from) {
                continue;
            }
            for (from, to) in moves[..n].iter().rev() {
                let _ = move_new(to, from, None);
            }
            return Err(e).at(to);
        }
    }
    Ok(joined)
}

/// Whether `at` is where macOS keeps a file's attributes on a disk with none, and
/// has gone where that file did.
fn went_along(at: &Path) -> bool {
    at.file_name().is_some_and(is_beside_a_file) && fs::symlink_metadata(at).is_err()
}

/// Each move that brings what `from` holds into the folder `to`, and each folder
/// that is in both, outermost first. What an earlier restore brought before it was cut
/// short needs none (#2701). An error when something else is in both.
fn what_goes_where(
    from: &Path,
    to: &Path,
    moves: &mut Vec<(PathBuf, PathBuf)>,
    joined: &mut Vec<(PathBuf, u32)>,
) -> io::Result<()> {
    let listed = fs::read_dir(from)?.map(|entry| entry.map(|entry| entry.path()));
    let mut listed = listed.collect::<io::Result<Vec<_>>>()?;
    // The file first, whose move takes the other along.
    listed.sort_by_key(|at| at.file_name().is_some_and(is_beside_a_file));
    for from in listed {
        let to = to.join(from.file_name().expect("it was listed"));
        let is_folder = |at: &Path| fs::symlink_metadata(at).is_ok_and(|there| there.is_dir());
        if !is_folder(&from) || !is_folder(&to) {
            if is_restored(&from, &to) {
                continue;
            }
            nothing_at(&to)?;
            moves.push((from, to));
            continue;
        }
        let mode = fs::symlink_metadata(&from)?.permissions().mode() & 0o7777;
        // To read it and to take from it.
        fs::set_permissions(&from, Permissions::from_mode(0o700))?;
        joined.push((to.clone(), mode));
        what_goes_where(&from, &to, moves, joined)?;
    }
    Ok(())
}

/// An error when there is something at `at`, a link that leads nowhere too.
fn nothing_at(at: &Path) -> io::Result<()> {
    match fs::symlink_metadata(at) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", at.display()))),
        Ok(_) => Err(already(at)),
    }
}

fn already(at: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, InTheWay::of_a_restore(at))
}

/// Rename `from`, made by spyc, to `to`, where nothing is. It keeps its mode, and
/// the flags and the ACL the system gave it, which is `had` when it was let be removed
/// since.
fn move_new(from: &Path, to: &Path, had: Option<kept::Had>) -> io::Result<()> {
    let kept = kept::let_go(from, had);
    // A folder moves to another only when its owner may write in it.
    let there = fs::symlink_metadata(from)?;
    let mode = there.permissions().mode();
    let closed = there.is_dir() && mode & 0o200 == 0;
    if closed {
        fs::set_permissions(from, Permissions::from_mode(mode | 0o200))?;
    }
    let moved = rename_new(from, to).inspect(|()| atomic::did(atomic::Step::Renamed));
    let at = if moved.is_ok() { to } else { from };
    if closed {
        let _ = fs::set_permissions(at, Permissions::from_mode(mode));
    }
    if let Some(kept) = kept {
        kept.give_back();
    }
    moved
}

/// Rename `from` to `to` if nothing is there. A filesystem that can't do that in one
/// step is asked first, so that there a file put in the way between the two is
/// replaced.
pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(Errno::INVAL | Errno::NOTSUP | Errno::NOSYS) => {
            nothing_at(to)?;
            fs::rename(from, to)?;
        }
        Err(Errno::EXIST) => return Err(already(to)),
        done => done?,
    }
    Ok(())
}
