//! A claim on a saved session (#1848): `link(2)`ed from its maker's own
//! file to the slot it takes ([`link_new`]), and read back
//! ([`read_linked`]). Until its maker removes its own name, a claim has
//! two, and [`super::read`] would set it aside as a file that may be
//! another of the user's, freeing a slot another spyc holds.

use std::io::{self, Read as _};
use std::path::Path;

use rustix::fs::{Mode, OFlags};

/// Link the file `from`, this user's own and not a link, to the new name
/// `to`, its folder made and checked as [`super::make_dir`] does, never
/// over what is there. What `link(2)` answered, and how many names
/// `from`'s file has after it: an NFS reply lost and the request sent
/// again answers `EEXIST` for a link it made, which the second name tells.
#[allow(clippy::useless_conversion)]
pub fn link_new(from: &Path, to: &Path) -> io::Result<(io::Result<()>, Option<u64>)> {
    let (dir, name) = super::split(from, false)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = rustix::fs::openat(&dir, name, flags, Mode::empty())?;
    super::own_file(&file, from)?;
    let answer = super::link_to(&dir, name, to)?;
    let links = rustix::fs::fstat(&file).map(|st| u64::from(st.st_nlink));
    Ok((answer, links.ok()))
}

/// The bytes of `path`, a claim [`link_new`] made, read through its
/// folder's handle without following a link: only a plain file of this
/// user's that no one else can write, however many names it has.
pub fn read_linked(path: &Path) -> io::Result<Vec<u8>> {
    let (dir, name) = super::split(path, false)?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = rustix::fs::openat(&dir, name, flags, Mode::empty())?;
    let st = super::own_file(&fd, path)?;
    if st.st_mode & 0o022 != 0 {
        return Err(super::refused(anyhow::anyhow!(
            "{} could be written by other users; spyc doesn't read it",
            path.display()
        )));
    }
    let mut out = Vec::new();
    std::fs::File::from(fd).read_to_end(&mut out)?;
    Ok(out)
}
