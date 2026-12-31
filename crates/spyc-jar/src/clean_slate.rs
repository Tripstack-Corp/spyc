//! What a jar's start leaves behind of its starter (#1845). A jar outlives
//! the spyc that started it, so what it inherits lasts as long as its
//! program: a file system that can't be unmounted, a pipe that never ends, a
//! `SIGTERM` that does nothing, a umask that opens or shuts its files, a core
//! limit that lets a crash write its program's output and its token to disk.
//!
//! macOS's start already hands a jar only its three streams (`spawn.rs`),
//! but not to one started by hand or through ssh, and Linux's hands over
//! every descriptor that isn't close-on-exec. So the jar itself lets go of
//! them, by number, before it opens anything.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use rustix::fs::Mode;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};

/// Where the system lists this process's open descriptors.
const OPEN: &str = if cfg!(target_os = "linux") {
    "/proc/self/fd"
} else {
    "/dev/fd"
};

/// The umask this image was started with, once [`settle`] has set its own.
static STARTERS: OnceLock<Mode> = OnceLock::new();

/// The core limit this image was started with, once [`settle`] has set its
/// own in its place.
static STARTERS_CORE: OnceLock<Rlimit> = OnceLock::new();

/// Close every descriptor above 2: at a fresh start, before anything is
/// opened and while there is one thread, so each is the starter's and none
/// is this process's own. Never in an upgrade's new image, which is handed
/// the jar's lock. It costs one listing and a call for each descriptor open,
/// whatever their limit. Where the system can't list them, they stay and the
/// jar starts all the same.
// SPYC-TRAP(jar-clean-slate): called first in a fresh start only. Later, or in
// a new image, it closes the jar's own descriptors by number: its lock, socket
// or PTY.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn close_strays() {
    let Ok(open) = std::fs::read_dir(OPEN) else {
        return;
    };
    // The listing's own descriptor is among them, and is closed by the time
    // the list is made: closing its number again is refused, no more.
    let strays: Vec<i32> = open
        .filter_map(|fd| fd.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .filter(|fd| *fd > 2)
        .collect();
    for fd in strays {
        let _ = nix::unistd::close(fd);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub const fn close_strays() {}

/// Set this image's own umask, core limit and signals, at every start of
/// one, an upgrade's too: its files are its user's alone, it leaves no core
/// file, and `SIGTERM`, `SIGINT`, `SIGQUIT` and `SIGHUP` end it, whatever its
/// starter ignored or blocked.
/// signal-hook's handler for each does what the signal's default does, as
/// the default itself can't be set without `unsafe`; an `exec` resets it.
pub fn settle() {
    let _ = STARTERS.set(rustix::process::umask(Mode::RWXG | Mode::RWXO));
    leave_no_core();
    for signal in [SIGTERM, SIGINT, SIGQUIT, SIGHUP] {
        let always = Arc::new(AtomicBool::new(true));
        let _ = signal_hook::flag::register_conditional_default(signal, always);
    }
    // After the handlers, so a signal that waited blocked ends the jar too.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use nix::sys::signal::{SigSet, SigmaskHow, pthread_sigmask};
        let _ = pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&SigSet::empty()), None);
    }
}

/// Set this process's soft core limit to 0, before it reads its token: its
/// memory holds that and its program's output (#1855). The hard limit stays,
/// so the program can be given its starter's soft one back.
// SPYC-TRAP(jar-no-core): the program's limit goes back through `pty-child`
// (`restore_core`), or it silently leaves no core files either.
fn leave_no_core() {
    let was = getrlimit(Resource::Core);
    let none = Rlimit {
        current: Some(0),
        ..was
    };
    if was != none && setrlimit(Resource::Core, none).is_ok() {
        let _ = STARTERS_CORE.set(was);
    }
}

/// Give this process, `pty-child`, the soft core limit `soft`, `None` for no
/// limit. One the system refuses stays at the jar's: the program matters more
/// than its core files.
pub fn restore_core(soft: Option<u64>) {
    let limit = Rlimit {
        current: soft,
        ..getrlimit(Resource::Core)
    };
    let _ = setrlimit(Resource::Core, limit);
}

/// The core limit the jar was started with, whose soft half its program gets
/// back; `None` in a process that didn't change its own.
pub fn starters_core() -> Option<Rlimit> {
    STARTERS_CORE.get().copied()
}

/// Have the calling thread take a change of the window (`SIGWINCH`), though
/// the process was started with it blocked. No program started from another
/// thread is changed: what a thread blocks is its own.
pub fn hear_window_changes() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use nix::sys::signal::{SigSet, SigmaskHow, Signal, pthread_sigmask};
        let mut change = SigSet::empty();
        change.add(Signal::SIGWINCH);
        let _ = pthread_sigmask(SigmaskHow::SIG_UNBLOCK, Some(&change), None);
    }
}

/// The umask the jar was started with, which its program gets; `None` in a
/// process that never set its own.
pub fn starters_umask() -> Option<Mode> {
    STARTERS.get().copied()
}
