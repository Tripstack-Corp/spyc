//! Where the forwards to other hosts' jars listen here: `remote/` in the
//! outermost of the socket directories, beside `jars/`, so a sweep of this
//! machine's jars reads none of them.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

use super::Reached;
use crate::pane::jar::{Place, place, take};
use crate::remote::{ForwardRequest, ForwardSpec, Ready, Target};

impl Reached<'_> {
    /// Where the forward to the jar at `socket` there listens here.
    pub(super) fn forward_of(&self, socket: &str) -> anyhow::Result<PathBuf> {
        ready(&self.start.place, &self.start.tab.host, socket)
    }

    /// Have the master forward `local` here to `socket` there; one it
    /// forwards already stays, unless what it listens on here has been tidied
    /// away, as macOS does in `$TMPDIR` after three days.
    pub(super) fn forward(&self, local: &Path, socket: &str) -> Result<(), String> {
        let spec = spec(local, socket)?;
        let ask = |request| {
            (self.link.ask_forward(request, ForwardSpec::Local(&spec))).map_err(|e| e.to_string())
        };
        ask(ForwardRequest::Forward)?;
        if local.symlink_metadata().is_err() {
            ask(ForwardRequest::Cancel)?;
            ask(ForwardRequest::Forward)?;
        }
        Ok(())
    }
}

/// The directory of the forwards, for a place whose socket directories are
/// `dirs`.
pub(super) fn dir(dirs: &[PathBuf]) -> PathBuf {
    dirs.first()
        .map_or_else(|| PathBuf::from("/"), |base| base.join("remote"))
}

/// What the token of the jar at `socket` on `host` is kept by, whichever spyc
/// has the tab: named by the SHA-256 of both, as a local jar's is by its tab, so
/// it is swept as a pane jar's and never as a session's. Nothing listens there.
pub(super) fn token_of(place: &Place, host: &str, socket: &str) -> PathBuf {
    place::socket_in(&dir(&place.dirs), &format!("{host}\0{socket}"))
}

/// The socket here where this spyc's connection to `host` reaches the jar at
/// `socket` there. It is this spyc's alone: ssh takes a path that is there
/// already for its own, so another spyc's connection to the same jar would
/// take the forward from this one's, and leave nothing listening as it ends.
pub(super) fn listens(place: &Place, host: &str, socket: &str) -> PathBuf {
    listens_in(&place.dirs, host, socket)
}

/// [`listens`], for a place whose socket directories are `dirs`.
pub(super) fn listens_in(dirs: &[PathBuf], host: &str, socket: &str) -> PathBuf {
    let spyc = take::own_spyc();
    place::socket_in(&dir(dirs), &format!("{host}\0{socket}\0{spyc}"))
}

/// [`listens`], its directory made this user's alone; why not, when it can't be.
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
    let forward = listens(place, host, socket);
    if let Some(long) = place::too_long(&forward) {
        anyhow::bail!("no forward to {host}: {long}");
    }
    Ok(forward)
}

/// Refused when `host`, `at`, can have no socket at `socket`: its `sun_path`
/// holds at most 103 bytes of a path on macOS and 107 on Linux.
pub(super) fn fits_there(host: &str, at: &Ready, socket: &str) -> anyhow::Result<()> {
    let most = match at.target {
        Target::MacosAarch64 => 103,
        Target::LinuxX86_64 | Target::LinuxAarch64 => 107,
    };
    anyhow::ensure!(
        socket.len() <= most,
        "{}, where spyc keeps a tab's socket on {host}, is too long a path for one: set a shorter \
         XDG_RUNTIME_DIR or TMPDIR there",
        at.sockets
    );
    Ok(())
}

/// What the master is asked to bring back: `socket` there to `local` here.
pub(super) fn spec_back(socket: &str, local: &Path) -> Result<String, String> {
    let here = spec_side(local, socket)?;
    Ok(format!("{socket}:{here}"))
}

/// What the master is asked to forward: `local` here to `socket` there.
pub(super) fn spec(local: &Path, socket: &str) -> Result<String, String> {
    let here = spec_side(local, socket)?;
    Ok(format!("{here}:{socket}"))
}

/// `local` as a forward names it, neither side holding the `:` that parts them.
fn spec_side<'a>(local: &'a Path, socket: &str) -> Result<&'a str, String> {
    local
        .to_str()
        .filter(|l| !l.contains(':') && !socket.contains(':'))
        .ok_or_else(|| format!("ssh can't forward {} to {socket}", local.display()))
}
