//! What is copied and is no file, folder or link: a named pipe, a socket or a device.
//! None is ever opened. A pipe holds up whoever opens it until its other end is open too, for ever if
//! that never is, what is read from it is gone from it, and a device may have no end.
//!
//! A pipe is made anew, as it has nothing of its own. A socket is its program's and a
//! device the system's: a copy leaves each out, brings the rest and says so at its end
//! ([`Copies::whole`]), and a move to another disk keeps its source.

use super::named::Named as _;
use super::own_source::Copies;
use std::ffi::CString;
use std::fs::{self, FileType, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

const PIPE: &str = "a named pipe";

/// What a copy didn't bring, and what that is.
pub(super) type LeftOut = (PathBuf, &'static str);

/// What one of `kind` is, `None` for a file, a folder or a link.
pub(super) fn what(kind: FileType) -> Option<&'static str> {
    if kind.is_fifo() {
        Some(PIPE)
    } else if kind.is_socket() {
        Some("a socket")
    } else if kind.is_block_device() || kind.is_char_device() {
        Some("a device")
    } else {
        None
    }
}

/// Bring `src`, which is `what` and as `there` says, to `dst`, or note that it isn't.
pub(super) fn bring(
    src: &Path,
    dst: &Path,
    (what, there): (&'static str, &Metadata),
    copies: &mut Copies,
) -> io::Result<()> {
    if copies.apart.unlocked {
        let why = format!("it is {what}, not a file");
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    if what != PIPE {
        copies.left_out.push((src.to_path_buf(), what));
        return Ok(());
    }
    copies.one_each(src, dst, |copies| {
        // An earlier copy brought it.
        if fs::symlink_metadata(dst).is_ok_and(|at| at.file_type().is_fifo()) {
            return Ok(());
        }
        match make_pipe(dst, there.permissions().mode() & 0o777) {
            Err(e) if holds_no_pipes(&e) => copies.left_out.push((src.to_path_buf(), what)),
            made => made.at(dst)?,
        }
        if copies.sources.moves() {
            super::moved::times(there, dst);
        }
        Ok(())
    })
}

/// Whether `e`, of making a pipe, says that the disk is of a kind that has none, as
/// exFAT is.
fn holds_no_pipes(e: &io::Error) -> bool {
    let no = [libc::EPERM, libc::ENOTSUP, libc::EOPNOTSUPP];
    e.raw_os_error().is_some_and(|e| no.contains(&e))
}

/// Make a named pipe at `at`, where nothing is.
// `mode_t` is 16 bits on macOS.
#[allow(clippy::useless_conversion)]
fn make_pipe(at: &Path, mode: u32) -> io::Result<()> {
    let path = CString::new(at.as_os_str().as_bytes())?;
    let bits = libc::mode_t::try_from(mode).unwrap_or(0o600);
    // SAFETY: `path` is a C string for the length of the call.
    if unsafe { libc::mkfifo(path.as_ptr(), bits) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The umask took some of it. A disk that holds no modes has the pipe all the same.
    let _ = fs::set_permissions(at, fs::Permissions::from_mode(mode));
    Ok(())
}

impl Copies {
    /// How many things were left out since [`Self::whole`] last said so.
    pub const fn left_out(&self) -> usize {
        self.left_out.len()
    }

    /// An error that names what was left out, if anything was.
    pub fn whole(&mut self) -> io::Result<()> {
        let left = std::mem::take(&mut self.left_out);
        let Some((first, what)) = left.first() else {
            return Ok(());
        };
        let first = spyc_jar::clean::shown_path(&first.to_string_lossy(), 60);
        let more = match left.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        let why = format!("not copied: '{first}' ({what}){more}");
        Err(io::Error::new(io::ErrorKind::Unsupported, why))
    }
}
