//! Why a program wasn't started, and what to do: no `spyc-jar` to run it
//! ([`NoUsableJar`]), which callers know by its type, a machine out of the
//! means to ([`short`]), or a state directory that keeps nothing ([`unkept`]).

use std::io;
use std::path::Path;

use super::place::{INSTEAD, Place, private_dir, tokens_dir};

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

/// Refused where `place`'s socket directories are there and aren't this user's
/// alone, or can't be written, so no jar could start: asked before a restart
/// ends the program it replaces. Whatever else is wrong the start itself says.
pub fn takes_a_socket(place: &Place) -> anyhow::Result<()> {
    use rustix::fs::{Access, access};
    use rustix::io::Errno;
    for dir in (place.dirs.iter()).filter(|d| d.symlink_metadata().is_ok()) {
        private_dir(dir).map_err(|e| anyhow::anyhow!("{e:#}. {INSTEAD}"))?;
    }
    let dir = place.sockets();
    match access(dir, Access::WRITE_OK | Access::EXEC_OK) {
        Err(e @ (Errno::ACCESS | Errno::PERM | Errno::ROFS)) => anyhow::bail!(
            "no jar can start in {}: {}. {INSTEAD}",
            dir.display(),
            io::Error::from(e)
        ),
        _ => Ok(()),
    }
}

/// Refused, naming the folder, where a start couldn't write its token or who
/// keeps it. Asked before a restart ends the program it replaces, in `place`,
/// or this user's when `None`. It only looks: nothing is made or written.
pub fn takes_a_token(place: Option<&Place>) -> anyhow::Result<()> {
    let tokens = match place {
        Some(place) => place.tokens.clone(),
        None => tokens_dir()?,
    };
    let owners = super::tokens::owners_beside(&tokens);
    for dir in [tokens, owners] {
        let made_in = dir.ancestors().find(|dir| !missing(dir)).unwrap_or(&dir);
        takes_files(made_in).map_err(|e| {
            anyhow::anyhow!(
                "{} can't be written: {e}. Mend that, or set $XDG_STATE_HOME to a directory of \
                 yours and start spyc again",
                dir.display()
            )
        })?;
    }
    Ok(())
}

/// Whether nothing is at `dir`, not even a link that leads nowhere.
fn missing(dir: &Path) -> bool {
    dir.symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// Why no file can be made in `dir`, when none can.
fn takes_files(dir: &Path) -> io::Result<()> {
    use rustix::fs::{Access, access};
    if !dir.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(access(
        dir,
        Access::READ_OK | Access::WRITE_OK | Access::EXEC_OK,
    )?)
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
