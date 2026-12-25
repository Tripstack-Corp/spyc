//! Where the forwards to other hosts' jars listen here: `remote/` in the
//! outermost of the socket directories, beside `jars/`, so a sweep of this
//! machine's jars reads none of them.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

use crate::pane::jar::Place;
use crate::pane::jar::place;

/// The directory of the forwards, for a place whose socket directories are
/// `dirs`.
pub(super) fn dir(dirs: &[PathBuf]) -> PathBuf {
    dirs.first()
        .map_or_else(|| PathBuf::from("/"), |base| base.join("remote"))
}

/// The socket here that reaches the jar at `socket` on `host`: named by the
/// SHA-256 of both, as a local jar's is by its tab, so its token is swept as a
/// pane jar's and never as a session's.
pub(super) fn path(place: &Place, host: &str, socket: &str) -> PathBuf {
    place::socket_in(&dir(&place.dirs), &format!("{host}\0{socket}"))
}

/// [`path`], its directory made this user's alone; why not, when it can't be.
pub(super) fn ready(place: &Place, host: &str, socket: &str) -> anyhow::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    place.prepare()?;
    let dir = dir(&place.dirs);
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("create {}", dir.display())),
    }
    place::private_dir(&dir)?;
    let forward = path(place, host, socket);
    if let Some(long) = place::too_long(&forward) {
        anyhow::bail!("no forward to {host}: {long}");
    }
    Ok(forward)
}

/// What the master is asked to forward: `local` here to `socket` there.
pub(super) fn spec(local: &Path, socket: &str) -> Result<String, String> {
    local
        .to_str()
        .filter(|l| !l.contains(':') && !socket.contains(':'))
        .map(|l| format!("{l}:{socket}"))
        .ok_or_else(|| format!("ssh can't forward {} to {socket}", local.display()))
}
