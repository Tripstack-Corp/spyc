//! A file put in place in one step only where none is, and told of just before
//! it is there: an archive's extracted member, which another program may save
//! over at any moment.

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;

use super::{Put, put_whole};

/// [`super::write`], only where no file is, `placing` handed the file, written, just
/// before it is there: `false` when another program put one at `path` first,
/// which stays.
pub fn write_new_telling(
    path: &Path,
    contents: &[u8],
    placing: &mut dyn FnMut(&std::fs::File) -> io::Result<()>,
) -> io::Result<bool> {
    use std::io::Write as _;
    put_whole(path, Put::IfNone, |file| {
        file.write_all(contents)?;
        placing(file)
    })
}

/// Rename `tmp` to `name`, both in `dir`, if nothing is there; else `tmp` goes.
/// A filesystem that can't do that in one step is asked first, so that there a
/// file put in the way between the two is replaced.
pub(super) fn rename_if_none(
    dir: &OwnedFd,
    tmp: &std::ffi::OsStr,
    name: &std::ffi::OsStr,
) -> rustix::io::Result<bool> {
    use rustix::io::Errno;
    let there = || rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW).is_ok();
    let flags = rustix::fs::RenameFlags::NOREPLACE;
    let put = match rustix::fs::renameat_with(dir, tmp, dir, name, flags) {
        Ok(()) => true,
        Err(Errno::EXIST) => false,
        Err(Errno::INVAL | Errno::NOTSUP | Errno::NOSYS) if there() => false,
        Err(Errno::INVAL | Errno::NOTSUP | Errno::NOSYS) => {
            rustix::fs::renameat(dir, tmp, dir, name).map(|()| true)?
        }
        Err(e) => return Err(e),
    };
    if !put {
        let _ = rustix::fs::unlinkat(dir, tmp, rustix::fs::AtFlags::empty());
    }
    Ok(put)
}
