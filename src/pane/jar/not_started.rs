//! Why a program wasn't started, and what to do: no `spyc-jar` to run it
//! ([`NoUsableJar`]), which callers know by its type, a machine out of the
//! means to ([`short`]), or a state directory that keeps nothing ([`unkept`]).

use std::io;
use std::path::{Path, PathBuf};

use super::place::{
    INSTEAD, Place, prepare_dirs, socket_in, this_users_dirs, tokens_dir, too_long,
};

/// No `spyc-jar` this session can start: none beside spyc, one that can't
/// run, or another build's. A tab or capture fails with it, saying what to do.
#[derive(Debug)]
pub struct NoUsableJar(pub String);

impl std::fmt::Display for NoUsableJar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = super::welcome::CHECK_INSTALL;
        write!(f, "no usable spyc-jar: {}. {hint}", self.0)
    }
}

impl std::error::Error for NoUsableJar {}

/// Refused where `place`'s socket directories can't be made, aren't this user's
/// alone or can't be written, so no jar could start: asked before a restart
/// ends the program it replaces. Whatever else is wrong the start itself says.
pub fn takes_a_socket(place: &Place) -> anyhow::Result<()> {
    place.prepare()?;
    writable(place.sockets())
}

/// Refused where no socket can be made in `dir`.
pub(super) fn writable(dir: &Path) -> anyhow::Result<()> {
    use rustix::fs::{Access, access};
    use rustix::io::Errno;
    match access(dir, Access::WRITE_OK | Access::EXEC_OK) {
        Err(e @ (Errno::ACCESS | Errno::PERM | Errno::ROFS)) => anyhow::bail!(
            "no jar can start in {}: {}. {INSTEAD}",
            dir.display(),
            io::Error::from(e)
        ),
        _ => Ok(()),
    }
}

/// [`Place::bindable_socket`], in the directory of sockets `dir`: one name fits
/// where another does.
pub(super) fn bindable_in(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let socket = socket_in(dir, name);
    if let Some(long) = too_long(&socket) {
        anyhow::bail!(
            "the directory for jars' sockets, {}, is too long: {long}. Set $XDG_RUNTIME_DIR \
             to a shorter one, or $TMPDIR where that isn't set, and start spyc again",
            dir.display()
        );
    }
    Ok(socket)
}

/// Refused, naming the folder, where a restart would end its program for
/// nothing: a folder for the new jar's socket is missing and can't be made, a
/// socket's path there would be too long (#1851), or [`takes_a_token`]. Asked in
/// `place`, or this user's when `None`, before the tab is handed to the start. A
/// folder that is there and won't do is left to [`takes_a_socket`], on the
/// start's worker, and the tab says so.
pub fn takes_a_start(place: Option<&Place>) -> anyhow::Result<()> {
    let dirs = place.map_or_else(this_users_dirs, |place| place.dirs.clone());
    if dirs.iter().any(|dir| dir.symlink_metadata().is_err()) {
        prepare_dirs(&dirs)?;
    }
    if let Some(sockets) = dirs.last() {
        bindable_in(sockets, "")?;
    }
    takes_a_token(place)
}

/// Refused, naming the folder, where a start couldn't keep its token or who
/// keeps it. Asked before a restart ends the program it replaces, in `place`,
/// or this user's when `None`. A file is put in each folder and taken away, as
/// only that tells what a start will meet.
pub fn takes_a_token(place: Option<&Place>) -> anyhow::Result<()> {
    let tokens = match place {
        Some(place) => place.tokens.clone(),
        None => tokens_dir()?,
    };
    super::tokens::takes_one(&tokens).map_err(|(dir, e)| takes_nothing(&dir, &e))
}

/// `dir`, in spyc's state directory, takes no file, as `e` says.
pub(super) fn takes_nothing(dir: &Path, e: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "{} can't be written: {e:#}. Mend that, or set $XDG_STATE_HOME to a directory of yours \
         and start spyc again",
        dir.display()
    )
}

/// The error of the OS under `e`, when one is.
fn os_error(e: &anyhow::Error) -> Option<i32> {
    e.chain().find_map(|cause| {
        let io = cause.downcast_ref::<io::Error>();
        let errno = cause.downcast_ref::<rustix::io::Errno>();
        io.and_then(io::Error::raw_os_error)
            .or_else(|| errno.map(|e| e.raw_os_error()))
    })
}

/// Whether `e` says that this machine is out of processes, memory, open files or
/// room on disk.
pub(super) fn out_of_means(e: &anyhow::Error) -> bool {
    use rustix::io::Errno;
    os_error(e).is_some_and(|os| {
        [
            Errno::AGAIN,
            Errno::NOMEM,
            Errno::MFILE,
            Errno::NFILE,
            Errno::NOSPC,
            Errno::DQUOT,
            Errno::FBIG,
        ]
        .iter()
        .any(|errno| errno.raw_os_error() == os)
    })
}

/// No jar can start for `why`, with no means left on this machine.
pub(super) fn short(why: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "no jar can start: {why}. This machine is short of processes, memory, open files or room \
         on disk. Free some"
    )
}

/// `e`, why the start's token or mark couldn't be kept, with what to do where
/// the OS refused it.
pub(super) fn unkept(e: anyhow::Error) -> anyhow::Error {
    if os_error(&e).is_none() {
        return e;
    }
    anyhow::anyhow!(
        "{e:#}. spyc notes a tab's start in its state directory: mend that, or set \
         $XDG_STATE_HOME to a directory of yours, and start spyc again"
    )
}
