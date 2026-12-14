//! The state directory's one way in. Every directory spyc makes under
//! `$XDG_STATE_HOME/spyc` is to be `0700` and every file `0600`, whatever the
//! umask, and nothing in it that isn't this user's, or is a link, read.

use std::path::Path;

#[cfg(test)]
thread_local! {
    static AS_UID: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The user spyc runs as, whose state this is.
pub fn this_uid() -> u32 {
    #[cfg(test)]
    if let Some(uid) = AS_UID.with(std::cell::Cell::get) {
        return uid;
    }
    rustix::process::getuid().as_raw()
}

/// Test-only: run `body` as though spyc ran as `uid`, so what this user made
/// reads as another user's.
#[cfg(test)]
pub fn as_uid<R>(uid: u32, body: impl FnOnce() -> R) -> R {
    AS_UID.with(|c| c.set(Some(uid)));
    let _g = std::mem::DropGuard::new((), |()| AS_UID.with(|c| c.set(None)));
    body()
}

/// At spyc's start: the state root at `root`, checked. It checks nothing.
pub fn settle_root_at(_root: &Path) -> anyhow::Result<()> {
    Ok(())
}
