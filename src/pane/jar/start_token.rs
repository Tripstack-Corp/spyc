//! A tab's start and the token kept for its socket's name (#2512). A running
//! jar can be reached only with its token, and the token of the jar a start
//! is starting takes that one's place, so a start that may yet be refused
//! writes none.
//!
//! - One start of a socket's jar goes at a time ([`Starting`]), from its look
//!   at the last jar to its own jar's welcome or its failure. Of two spycs
//!   that restore one session at once, the second finds the first's jar there
//!   and writes nothing. A take-back leaves a jar alone while its start holds
//!   the lock ([`under_way`]), so none has the program of a start that is yet
//!   to ask for it (#2435).
//! - A start asks what refuses it (`ending::clear_for_start`) before it keeps
//!   its token ([`StartToken`]), so neither a refusal nor a crash midway loses
//!   a running jar's.
//! - Its token is in place before its jar runs, and so before anything can ask
//!   that jar. A start whose jar doesn't come up puts back what it found.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context;

use super::place::{INSTEAD, Place};
use super::{END_HELD_WAIT, ENDING_POLL, Watch, ending, tokens};
use crate::state::private;

/// What a tab says while it waits for another start of its jar.
pub(super) const ANOTHER_START: &str = "This tab is already starting. Waiting…";

/// The lock a start of the jar at a socket holds: a `flock` on a file beside
/// the socket, so two starts in one spyc exclude each other as two spycs' do,
/// and a crash lets it go. The file goes with the start.
pub(super) struct Starting {
    file: std::fs::File,
    path: PathBuf,
}

impl Starting {
    /// Take the lock for a start at `socket`, waiting for another start there
    /// while its tab, `watch`ed, is wanted, up to [`END_HELD_WAIT`]. Refused as
    /// `earlier` refuses for the program the tab had, before any wait: that
    /// other start may be the one that started it, and the tab then knows it
    /// may still run. Refused too as soon as a jar there says its program runs,
    /// as that other start's does.
    pub(super) fn alone_at(
        socket: &Path,
        watch: Option<&Watch>,
        earlier: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<Self> {
        let until = Instant::now() + END_HELD_WAIT;
        let mut earlier = Some(earlier);
        loop {
            if let Some(taken) = Self::now_at(socket)? {
                return Ok(taken);
            }
            if let Some(earlier) = earlier.take() {
                earlier()?;
                if let Some(w) = watch {
                    w.say(ANOTHER_START);
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if ending::says_it_runs(socket, left) {
                return Err(ending::still_runs(socket));
            }
            anyhow::ensure!(
                watch.is_none_or(Watch::wanted),
                "the tab closed while another start of its jar was under way"
            );
            anyhow::ensure!(
                !left.is_zero(),
                "gave up after {} s: this tab's jar is still being started at {}",
                END_HELD_WAIT.as_secs(),
                socket.display()
            );
            std::thread::sleep(ENDING_POLL);
        }
    }

    /// The lock for `socket`, taken without waiting; `None` while a start
    /// there holds it.
    fn now_at(socket: &Path) -> anyhow::Result<Option<Self>> {
        use rustix::fs::{FlockOperation, OFlags, flock};
        let path = lock_path(socket);
        loop {
            let file = private::open_file(&path, OFlags::empty())
                .map_err(|e| anyhow::anyhow!("open {}: {e}. {INSTEAD}", path.display()))?;
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {
                    let path = path.clone();
                    let taken = Self { file, path };
                    if taken.is_at_its_path() {
                        return Ok(Some(taken));
                    }
                    // The start before this one removed the file since it was
                    // opened: the next is another file.
                }
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
                Err(e) => return Err(e).with_context(|| format!("lock {}", path.display())),
            }
        }
    }

    /// Whether the file held is the one at its path still.
    fn is_at_its_path(&self) -> bool {
        private::look(&self.path).is_ok_and(|at| at.is_open_in(&self.file).unwrap_or(false))
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        // Removed while it's held, so a start that waits on it opens another.
        if self.is_at_its_path() {
            let _ = private::remove(&self.path);
        }
        // A child forked meanwhile and not yet exec'd has a copy of it.
        let _ = rustix::fs::flock(&self.file, rustix::fs::FlockOperation::Unlock);
    }
}

/// The lock file of a start at `socket`.
fn lock_path(socket: &Path) -> PathBuf {
    let mut path = socket.as_os_str().to_owned();
    path.push(".starting");
    path.into()
}

/// Whether a start holds the lock for `socket` now. Nothing is made there, and
/// two that look at once don't meet: each asks for a shared lock, let go at once.
/// A lock that can't be looked at holds no take-back up.
pub(super) fn under_way(socket: &Path) -> bool {
    use rustix::fs::{FlockOperation, flock};
    let Ok(file) = private::open_read(&lock_path(socket)) else {
        return false;
    };
    let held = flock(&file, FlockOperation::NonBlockingLockShared);
    // A child forked meanwhile and not yet exec'd has a copy of it.
    let _ = flock(&file, FlockOperation::Unlock);
    held == Err(rustix::io::Errno::WOULDBLOCK)
}

/// The jar at `socket` whose token is `token` has gone: forget that token and
/// its start's mark, but not those of a start there since, going now or done.
/// Whether they went.
pub(super) fn forget_gone(place: &Place, socket: &Path, token: &[u8]) -> bool {
    let Ok(Some(_starting)) = Starting::now_at(socket) else {
        return false;
    };
    tokens::load(place, socket).as_deref() == Some(token) && tokens::forget(place, socket)
}

/// The token a start keeps for a jar that isn't up yet. Dropped before
/// [`Self::its_jar_runs`], it puts back what the start found, its jar never
/// spawned, or gone; a start that skips the lock (an older spyc's) and kept
/// its own there since keeps it.
#[must_use = "dropping it gives the token back at once"]
pub(super) struct StartToken<'a> {
    place: &'a Place,
    socket: &'a Path,
    token: Vec<u8>,
    found: Option<tokens::Found>,
    jar_up: bool,
    /// Let go once the token is given back.
    _starting: Starting,
}

impl<'a> StartToken<'a> {
    /// Keep a new token for the jar at `socket`, in the start that holds
    /// `starting`. One that can't be kept leaves what was there.
    pub(super) fn save_new(
        place: &'a Place,
        socket: &'a Path,
        starting: Starting,
    ) -> anyhow::Result<Self> {
        let start = Self {
            place,
            socket,
            token: tokens::new()?,
            found: tokens::found(place, socket),
            jar_up: false,
            _starting: starting,
        };
        tokens::save(place, socket, &start.token)?;
        Ok(start)
    }

    pub(super) fn bytes(&self) -> &[u8] {
        &self.token
    }

    /// The start's own jar welcomed it: the token is that jar's.
    pub(super) fn its_jar_runs(mut self) {
        self.jar_up = true;
    }
}

impl Drop for StartToken<'_> {
    fn drop(&mut self) {
        // A panic may leave the jar running, and only this token reaches it.
        if self.jar_up || std::thread::panicking() {
            return;
        }
        if let Err(e) =
            tokens::give_back_start(self.place, self.socket, &self.token, self.found.as_ref())
        {
            crate::spyc_debug!(
                "jar start: the token at {} wasn't given back: {e:#}",
                self.socket.display()
            );
        }
    }
}
